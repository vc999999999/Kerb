use crate::adapters::{claude_code, codex, opencode_acp};
use crate::adapters::runtime::RuntimeManager;
use crate::attention::evaluate_toast;
use crate::coordinator;
use crate::event_hub::EventHub;
use crate::protocol::{
    BlockedKind, BootstrapState, CompactionReport, DiffFileSnapshot, EventKind, EventSource,
    GlobalSettings, HarnessEvent, HubEnvelope, NewEvent, PlanTaskItem, Project, ReviewComment,
    Task, TaskDetail, new_id,
};
use crate::quota;
use crate::store::{EventStore, blobs, slugify_short};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeStatus {
    pub opencode_available: bool,
    pub opencode_path: Option<String>,
    pub claude_available: bool,
    pub claude_path: Option<String>,
    pub codex_available: bool,
    pub codex_path: Option<String>,
    pub repo_valid: bool,
    pub repo_root: Option<String>,
    pub repo_error: Option<String>,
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
pub struct MergeSafetyStatus {
    pub is_real_worktree: bool,
    #[serde(default)]
    pub is_direct_checkout: bool,
    pub disk_usage_bytes: i64,
    pub report: SafetyCheckReport,
}

fn is_task_adapter_available(store: &EventStore, project_id: &str) -> bool {
    let Ok(project) = store.get_project(project_id) else {
        return false;
    };
    let settings = store.get_global_settings();
    let adapter = coordinator::resolve_effective_adapter(&project, &settings);
    coordinator::is_adapter_binary_available(adapter, &settings)
}

fn is_specific_adapter_available(store: &EventStore, adapter_kind: &str) -> bool {
    let settings = store.get_global_settings();
    let normalized = crate::adapters::normalize_adapter_kind(adapter_kind);
    coordinator::is_adapter_binary_available(normalized, &settings)
}

fn build_runtime_status(store: &EventStore, repo_path: &str) -> RuntimeStatus {
    let settings = store.get_global_settings();
    let oc_ov = (!settings.opencode_bin.trim().is_empty()).then_some(settings.opencode_bin.as_str());
    let cl_ov = (!settings.claude_bin.trim().is_empty()).then_some(settings.claude_bin.as_str());
    let cx_ov = (!settings.codex_bin.trim().is_empty()).then_some(settings.codex_bin.as_str());

    let oc = opencode_acp::resolve_opencode_binary_with_override(oc_ov);
    let cl = claude_code::resolve_claude_binary(cl_ov);
    let cx = codex::resolve_codex_binary(cx_ov);

    match worktree::validate_git_repo(repo_path) {
        Ok(info) => RuntimeStatus {
            opencode_available: oc.is_some(),
            opencode_path: oc.map(|p| p.to_string_lossy().to_string()),
            claude_available: cl.is_some(),
            claude_path: cl.map(|p| p.to_string_lossy().to_string()),
            codex_available: cx.is_some(),
            codex_path: cx.map(|p| p.to_string_lossy().to_string()),
            repo_valid: true,
            repo_root: Some(info.root.to_string_lossy().to_string()),
            repo_error: None,
        },
        Err(err) => RuntimeStatus {
            opencode_available: oc.is_some(),
            opencode_path: oc.map(|p| p.to_string_lossy().to_string()),
            claude_available: cl.is_some(),
            claude_path: cl.map(|p| p.to_string_lossy().to_string()),
            codex_available: cx.is_some(),
            codex_path: cx.map(|p| p.to_string_lossy().to_string()),
            repo_valid: false,
            repo_root: None,
            repo_error: Some(err.to_string()),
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
    let saved = state
        .store
        .save_global_settings(&settings)
        .map_err(|e| e.to_string())?;
    let projects = state.store.list_projects().map_err(|e| e.to_string())?;
    let first_repo = projects
        .first()
        .map(|p| p.repo_path.as_str())
        .unwrap_or("");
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
    state
        .store
        .update_project_adapter(&project_id, adapter_override.as_deref())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn pick_directory(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |folder| {
        let path = folder.and_then(|f| f.into_path().ok()).map(|p| p.to_string_lossy().to_string());
        let _ = tx.send(path);
    });
    rx.await.map_err(|_| "目录选择对话框已取消".to_string())
}

#[tauri::command]
pub fn scan_orphan_worktrees(state: State<'_, AppState>) -> Result<Vec<OrphanWorktreeInfo>, String> {
    let boot = state.store.get_bootstrap_state().map_err(|e| e.to_string())?;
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
    let boot = state.store.get_bootstrap_state().map_err(|e| e.to_string())?;
    let projects = boot.projects;
    let active_paths: Vec<String> = boot
        .tasks
        .into_iter()
        .filter(|t| !t.state.is_hidden_archive())
        .map(|t| t.worktree_path)
        .collect();
    let res = worktree::clean_orphan_worktrees(
        &worktree::default_worktree_root(),
        &active_paths,
    );
    if res.0 > 0 {
        for p in projects {
            worktree::prune_repo_worktrees(&worktree::expand_tilde(&p.repo_path));
        }
    }
    Ok(res)
}

#[tauri::command]
pub fn get_task_live_diff(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<Vec<DiffFileSnapshot>, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    if !worktree::is_real_worktree(&task.worktree_path) {
        return Err("演示任务未绑定真实 Git Worktree".to_string());
    }
    let wt_path = worktree::expand_tilde(&task.worktree_path);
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
    let tasks = coordinator::dispatch_plan_items::<fn(&Task, usize) -> Option<opencode_acp::AcpSpawnConfig>>(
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
            "text": format!("已确认拆解计划，并发拉起 {} 个独立 Worktree 任务。", tasks.len())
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
                "text": format!("已取消派发计划 ({})。", &plan_id[..plan_id.len().min(8)])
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
    state
        .store
        .compact_cold_events(retention_days.unwrap_or(30))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn read_event_blob(state: State<'_, AppState>, raw_ref: String) -> Result<String, String> {
    blobs::read_blob_confined(&raw_ref, state.store.blobs_dir())
}

#[tauri::command]
pub fn update_coordinator_instructions(
    state: State<'_, AppState>,
    project_id: String,
    instructions: String,
) -> Result<Project, String> {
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
    let info = worktree::validate_git_repo(&repo_path).map_err(|e| e.to_string())?;
    let root_str = info.root.to_string_lossy().to_string();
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
    let info = worktree::validate_git_repo(&repo_path).map_err(|e| e.to_string())?;
    let root_str = info.root.to_string_lossy().to_string();
    let existing = state.store.list_projects().map_err(|e| e.to_string())?;
    if existing.iter().any(|p| p.repo_path == root_str) {
        return Err(format!("仓库 {} 已在项目列表中", info.name));
    }
    let instr = coordinator_instructions
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            "平时静默不刷过程播报；仅在 Blocked / Failed / Done 时用 3 句以内人话汇报；改动保持最小并附验证结果。"
                .to_string()
        });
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
pub fn remove_project(state: State<'_, AppState>, project_id: String) -> Result<(), String> {
    if let Ok(tasks) = state.store.list_tasks_by_project(&project_id) {
        for t in tasks {
            if state.runtime.is_task_running(&t.id) {
                state.runtime.cancel_task(&t.id);
            }
        }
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
) -> Result<Vec<Task>, String> {
    coordinator::handle_coordinator_chat_async(
        &state.store,
        &state.hub,
        &state.runtime,
        &project_id,
        &message,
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
    let project = state
        .store
        .get_project(&project_id)
        .map_err(|e| e.to_string())?;
    let settings = state.store.get_global_settings();
    let adapter_ok = is_task_adapter_available(&state.store, &project_id);
    let repo_info = worktree::validate_git_repo(&project.repo_path).ok();

    let (real_wt, is_live) = match (repo_info, adapter_ok) {
        (Some(repo), true) => {
            let use_direct = settings.default_workspace_mode == "direct";
            if use_direct {
                let active_tasks = state
                    .store
                    .list_tasks_by_project(&project_id)
                    .unwrap_or_default();
                let busy = worktree::find_busy_direct_checkout_tasks(
                    &repo.root,
                    active_tasks
                        .iter()
                        .filter(|t| !t.state.is_hidden_archive() && t.state != crate::protocol::TaskState::Done && t.state != crate::protocol::TaskState::Failed)
                        .map(|t| (t.title.as_str(), t.worktree_path.as_str())),
                );
                if busy.is_empty() {
                    (
                        Some((repo.root.to_string_lossy().to_string(), repo.default_branch.clone())),
                        true,
                    )
                } else {
                    // Main checkout is busy: automatically fall back to an isolated worktree
                    let branch = format!("kerb/{}", slugify_short(&title));
                    let wt_root = worktree::default_worktree_root();
                    let wt = worktree::create_worktree_with_setup(
                        &repo.root,
                        &repo.name,
                        &repo.default_branch,
                        &branch,
                        &wt_root,
                        Some(&settings.worktree_setup_command),
                    )
                    .map_err(|e| format!("主目录正被「{}」占用，自动切 Worktree 失败: {e}", busy.join("、")))?;
                    (
                        Some((wt.path.to_string_lossy().to_string(), wt.branch)),
                        true,
                    )
                }
            } else {
                let branch = format!("kerb/{}", slugify_short(&title));
                let wt_root = worktree::default_worktree_root();
                let wt = worktree::create_worktree_with_setup(
                    &repo.root,
                    &repo.name,
                    &repo.default_branch,
                    &branch,
                    &wt_root,
                    Some(&settings.worktree_setup_command),
                )
                .map_err(|e| format!("创建 Git Worktree 失败: {e}"))?;
                (
                    Some((wt.path.to_string_lossy().to_string(), wt.branch)),
                    true,
                )
            }
        }
        _ => (None, false),
    };

    let real_wt_ref = real_wt
        .as_ref()
        .map(|(path, branch)| (path.as_str(), branch.as_str()));

    let (task, emitted) = state
        .store
        .create_task_with_dispatch(&project_id, &title, &prompt, real_wt_ref, is_live)
        .map_err(|e| e.to_string())?;

    for (ev, t) in emitted {
        emit_pair(&state.store, &state.hub, ev, t);
    }

    if is_live {
        let full_prompt =
            coordinator::build_prompt_with_instructions(&project.coordinator_instructions, &prompt);
        state
            .runtime
            .spawn_task_turn(task.clone(), full_prompt, None);
    }

    Ok(task)
}

#[tauri::command]
pub async fn send_task_message(
    state: State<'_, AppState>,
    task_id: String,
    body: String,
) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let adapter_ok = is_specific_adapter_available(&state.store, &task.adapter_kind);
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

    if worktree::is_real_worktree(&task.worktree_path)
        && adapter_ok
        && !state.runtime.is_task_running(&task_id)
    {
        if let Ok((st_ev, st_task)) = state.store.append_event(NewEvent {
            task_id: Some(task_id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::StateChanged,
            payload: json!({ "to": "running", "stage": "继续执行补充指令..." }),
        }) {
            emit_pair(&state.store, &state.hub, st_ev, st_task.clone());
            if let Some(fresh) = st_task {
                state.runtime.spawn_task_turn(fresh, body, None);
            }
        }
    }

    Ok(emit_pair(&state.store, &state.hub, ev, updated))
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
    let is_real = worktree::is_real_worktree(&task.worktree_path);
    let adapter_ok = is_specific_adapter_available(&state.store, &task.adapter_kind);

    let mut disk_override: Option<i64> = None;
    if action_id == "clean" && is_real {
        let wt_path = worktree::expand_tilde(&task.worktree_path);
        let _reclaimed = quota::clean_worktree_caches(&wt_path);
        let remaining = worktree::estimate_dir_bytes(&wt_path, 6);
        let _ = state.store.update_task_disk_usage(&task_id, remaining);
        disk_override = Some(remaining);
    }

    let mut matched_conflict: Option<(String, Vec<String>)> = None;
    if let Ok(detail) = state.store.get_task_detail(&task_id) {
        for prev_ev in detail.events.iter().rev() {
            if prev_ev.payload.get("card_id").and_then(|v| v.as_str()) == Some(&card_id) {
                if matches!(action_id.as_str(), "allow_once" | "allow_task") {
                    if let Some(rule) = prev_ev.payload.get("vault_rule").and_then(|v| v.as_str()) {
                        let scope = if action_id == "allow_task" {
                            state.runtime.allow_vault_rule_for_task(&task_id, rule);
                            "task_session"
                        } else {
                            "once"
                        };
                        let _ = state.store.record_permission_grant(&task_id, scope, rule);
                    }
                }
                if action_id == "auto_rebase" {
                    let target_branch = prev_ev
                        .payload
                        .get("target_branch")
                        .and_then(|v| v.as_str())
                        .unwrap_or("main")
                        .to_string();
                    let files = prev_ev
                        .payload
                        .get("conflict_files")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| x.as_str().map(String::from))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    matched_conflict = Some((target_branch, files));
                }
                break;
            }
        }
    }

    let woke_permission = state.runtime.resolve_decision(&card_id, &action_id);
    let can_spawn_resume =
        !woke_permission && is_real && adapter_ok && !state.runtime.is_task_running(&task_id);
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
            project_id: task.project_id,
            source: EventSource::User,
            kind: EventKind::DecisionResolved,
            payload,
        })
        .map_err(|e| e.to_string())?;

    if can_spawn_resume
        && (matches!(
            action_id.as_str(),
            "expand" | "clean" | "retry" | "auto_rebase" | "allow_once" | "allow_task"
        ) || reject_replan)
    {
        if let Some(fresh_task) = updated.clone() {
            let resume_prompt = if reject_replan {
                "用户拒绝了刚才受限或超配额的操作，请勿执行该操作，改用安全且轻量的替代方案继续完成任务。".to_string()
            } else {
                match action_id.as_str() {
                    "expand" => "已批准扩容磁盘配额，请继续完成当前任务。".to_string(),
                    "clean" => "已清理可重建缓存，请继续完成当前任务。".to_string(),
                    "auto_rebase" => {
                        if let Some((target_branch, files)) = matched_conflict {
                            let files_joined = if files.is_empty() {
                                "（见 git status）".to_string()
                            } else {
                                files.join("、")
                            };
                            format!(
                                "合入分支 `{target_branch}` 时以下文件发生冲突：{files_joined}。请执行 `git rebase {target_branch}` 解决所有冲突并跑通测试后结束。"
                            )
                        } else {
                            "合入主分支时发生冲突，请执行 git rebase main（或目标默认分支）解决所有冲突并跑通测试后结束。".to_string()
                        }
                    }
                    "allow_once" | "allow_task" => "已批准该操作，请继续完成当前任务。".to_string(),
                    _ => "已重置熔断计数，请排查上次失败原因并继续完成当前任务。".to_string(),
                }
            };
            state.runtime.spawn_task_turn(fresh_task, resume_prompt, None);
        }
    }

    Ok(emit_pair(&state.store, &state.hub, ev, updated))
}

#[tauri::command]
pub fn cancel_task(state: State<'_, AppState>, task_id: String) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    state.runtime.cancel_task(&task_id);
    let (ev, updated) = state
        .store
        .append_event(NewEvent {
            task_id: Some(task_id),
            project_id: task.project_id,
            source: EventSource::User,
            kind: EventKind::StateChanged,
            payload: json!({
                "from": task.state.as_str(),
                "to": "failed",
                "stage": "已手动中止"
            }),
        })
        .map_err(|e| e.to_string())?;
    Ok(emit_pair(&state.store, &state.hub, ev, updated))
}

#[tauri::command]
pub async fn retry_task(state: State<'_, AppState>, task_id: String) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let adapter_ok = is_specific_adapter_available(&state.store, &task.adapter_kind);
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

    if worktree::is_real_worktree(&task.worktree_path)
        && adapter_ok
        && !state.runtime.is_task_running(&task_id)
    {
        if let Some(fresh) = updated.clone() {
            state
                .runtime
                .spawn_task_turn(fresh, "请排查上次中断原因并继续完成本任务。".to_string(), None);
        }
    }

    Ok(emit_pair(&state.store, &state.hub, ev, updated))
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
    state.runtime.cancel_task(&task_id);

    // Only delete linked worktrees (`.git` is a file); never remove a direct main repo checkout!
    if worktree::is_linked_worktree(&task.worktree_path) {
        let wt_path = worktree::expand_tilde(&task.worktree_path);
        let repo_root = worktree::expand_tilde(&project.repo_path);
        worktree::remove_worktree(&repo_root, &wt_path, force.unwrap_or(true))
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
pub fn diff_checkpoint(
    state: State<'_, AppState>,
    task_id: String,
    checkpoint_id: String,
) -> Result<Vec<DiffFileSnapshot>, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    if !worktree::is_real_worktree(&task.worktree_path) {
        return Err("演示任务未绑定真实 Git Worktree，无法计算快照 Diff".to_string());
    }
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
    let wt_path = worktree::expand_tilde(&task.worktree_path);
    worktree::checkpoint::diff_between_trees(&wt_path, from_oid, &target.git_tree_oid)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn restore_checkpoint(
    state: State<'_, AppState>,
    task_id: String,
    checkpoint_id: String,
) -> Result<HubEnvelope, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    if !worktree::is_real_worktree(&task.worktree_path) {
        return Err("演示任务未绑定真实 Git Worktree，无法执行回退".to_string());
    }
    let cp = state
        .store
        .get_checkpoint(&checkpoint_id)
        .map_err(|e| e.to_string())?;

    if state.runtime.is_task_running(&task_id) {
        state.runtime.cancel_task(&task_id);
    }

    let wt_path = worktree::expand_tilde(&task.worktree_path);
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

    if !worktree::is_real_worktree(&task.worktree_path) {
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

    if !worktree::is_linked_worktree(&task.worktree_path) {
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

    let wt_path = worktree::expand_tilde(&task.worktree_path);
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
    let (ev, updated) = state
        .store
        .submit_review_comments(&task_id)
        .map_err(|e| e.to_string())?;

    if let Some(task) = updated.clone() {
        let adapter_ok = is_specific_adapter_available(&state.store, &task.adapter_kind);
        if worktree::is_real_worktree(&task.worktree_path)
            && adapter_ok
            && !state.runtime.is_task_running(&task_id)
        {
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
                .spawn_task_turn(task, prompt_lines.join("\n"), None);
        }
    }

    Ok(emit_pair(&state.store, &state.hub, ev, updated))
}

#[tauri::command]
pub fn merge_task(state: State<'_, AppState>, task_id: String) -> Result<Vec<HubEnvelope>, String> {
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let project = state
        .store
        .get_project(&task.project_id)
        .map_err(|e| e.to_string())?;

    if worktree::is_real_worktree(&task.worktree_path) && !worktree::is_linked_worktree(&task.worktree_path) {
        if state.runtime.is_task_running(&task_id) {
            return Err("主目录任务仍在运行中，请先中止后再标记合入".to_string());
        }
    } else if worktree::is_linked_worktree(&task.worktree_path) {
        let wt_path = worktree::expand_tilde(&task.worktree_path);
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
                return Err(format!("合并冲突（{conflict_list}），已生成拍板卡可交给 Agent 自动 Rebase"));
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
    let task = state.store.get_task(&task_id).map_err(|e| e.to_string())?;
    let expanded = worktree::expand_tilde(&task.worktree_path);
    if expanded.is_dir() {
        return worktree::open_in_external_target(&expanded, &target);
    }
    // Fallback to project repo_path if the task is a demo placeholder or recycled worktree
    let project = state
        .store
        .get_project(&task.project_id)
        .map_err(|e| e.to_string())?;
    let repo_dir = worktree::expand_tilde(&project.repo_path);
    if repo_dir.is_dir() {
        return worktree::open_in_external_target(&repo_dir, &target);
    }
    Err(format!("任务目录不存在: {}", expanded.display()))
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

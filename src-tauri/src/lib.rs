pub mod adapters;
pub mod attention;
pub mod commands;
pub mod coordinator;
pub mod event_hub;
pub mod harness;
pub mod protocol;
pub mod quota;
pub mod security;
pub mod store;
pub mod worktree;

use crate::adapters::runtime::RuntimeManager;
use crate::commands::AppState;
use crate::event_hub::EventHub;
use crate::store::EventStore;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::Manager;

fn resolve_db_path(app: &tauri::AppHandle) -> PathBuf {
    if let Ok(custom) = std::env::var("KERB_DB_PATH") {
        let p = PathBuf::from(custom);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("kerb-live.db")
}

// Keep the lock for the lifetime of the app. A second process must not mark live tasks as interrupted.
#[cfg(unix)]
struct LiveLock(std::fs::File);

#[cfg(unix)]
impl Drop for LiveLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

#[cfg(unix)]
fn lock_live_db(path: &std::path::Path) -> std::io::Result<LiveLock> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // macOS file locks on the database itself conflict with SQLite's WAL locks.
    let mut lock_path = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_owned())
        .into_os_string();
    lock_path.push(".lock");
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock_path)?;
    file.try_lock()
        .map_err(|e| std::io::Error::other(format!("Live 数据库已被占用: {e}")))?;
    Ok(LiveLock(file))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let store = Arc::new(match std::env::var("KERB_MODE").as_deref() {
                #[cfg(debug_assertions)]
                Ok("demo") => EventStore::demo()?,
                Ok("live") | Err(std::env::VarError::NotPresent) => {
                    let path = resolve_db_path(app.handle());
                    #[cfg(unix)]
                    app.manage(lock_live_db(&path)?);
                    let store = EventStore::open(&path)?;
                    store.reconcile_interrupted_tasks()?;
                    let _ = store.run_memory_sleep_tidy();
                    let _ = store.purge_expired_deleted_tasks(24);
                    let _ = store.compact_cold_events(30);
                    store
                }
                #[cfg(debug_assertions)]
                _ => return Err("KERB_MODE 仅支持 live 或 demo".into()),
                #[cfg(not(debug_assertions))]
                _ => return Err("正式构建仅支持 Live 模式".into()),
            });

            let is_demo = store.is_demo();
            let purge_store = store.clone();
            let ap_store = store.clone();
            let hub = Arc::new(EventHub::new(256));
            hub.attach_app(app.handle().clone(), !is_demo);
            let ap_hub = hub.clone();

            let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
            let ap_runtime = runtime.clone();
            let bridge_store = store.clone();
            let bridge_hub = hub.clone();
            let bridge_runtime = runtime.clone();

            app.manage(AppState {
                store,
                hub,
                runtime,
            });
            if !is_demo {
                let sock_path = harness::lead_bridge::resolve_control_sock_path();
                let rt_handle =
                    tauri::async_runtime::block_on(async { tokio::runtime::Handle::current() });
                match harness::lead_bridge::start_lead_bridge_with_handle(
                    bridge_store,
                    bridge_hub,
                    bridge_runtime,
                    sock_path,
                    rt_handle,
                ) {
                    Ok(bridge) => {
                        app.manage(bridge);
                    }
                    Err(err) => {
                        eprintln!("Kerb lead bridge failed to start: {err}");
                    }
                }
                tauri::async_runtime::spawn(async move {
                    let mut interval =
                        tokio::time::interval(std::time::Duration::from_secs(3600));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    interval.tick().await;
                    loop {
                        interval.tick().await;
                        let _ = purge_store.purge_expired_deleted_tasks(24);
                    }
                });
                tauri::async_runtime::spawn(async move {
                    let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    interval.tick().await;
                    loop {
                        interval.tick().await;
                        if let Ok(due) = ap_store.list_due_autopilots() {
                            for ap in due {
                                if ap
                                    .last_task_id
                                    .as_deref()
                                    .is_some_and(|tid| ap_runtime.is_task_running(tid))
                                {
                                    continue;
                                }
                                let _ = commands::dispatch_autopilot_task(
                                    &ap_store,
                                    &ap_hub,
                                    &ap_runtime,
                                    &ap,
                                )
                                .await;
                            }
                        }
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_state,
            commands::get_runtime_status,
            commands::get_all_runtime_statuses,
            commands::get_global_settings,
            commands::update_global_settings,
            commands::update_coordinator_instructions,
            commands::update_project_adapter,
            commands::set_project_repo,
            commands::add_project,
            commands::quick_init_workspace,
            commands::remove_project,
            commands::pick_directory,
            commands::scan_orphan_worktrees,
            commands::clean_orphan_worktrees,
            commands::get_task_live_diff,
            commands::send_coordinator_message,
            commands::confirm_dispatch_plan,
            commands::cancel_dispatch_plan,
            commands::compact_cold_events,
            commands::read_event_blob,
            commands::get_task_detail,
            commands::ack_task_alert,
            commands::toggle_task_mute,
            commands::create_task,
            commands::send_task_message,
            commands::resolve_decision,
            commands::steer_task,
            commands::steer_task_sampling,
            commands::list_autopilots,
            commands::create_autopilot,
            commands::toggle_autopilot,
            commands::delete_autopilot,
            commands::run_autopilot_now,
            commands::get_harness_dna,
            commands::list_harness_proposals,
            commands::create_harness_rule,
            commands::toggle_harness_rule,
            commands::delete_harness_rule,
            commands::resolve_harness_proposal,
            commands::probe_harness_proposal,
            commands::probe_verify_gate_command,
            commands::export_harness_dna,
            commands::cancel_task,
            commands::retry_task,
            commands::archive_task,
            commands::delete_task,
            commands::diff_checkpoint,
            commands::restore_checkpoint,
            commands::get_merge_safety,
            commands::save_review_comment,
            commands::delete_review_comment,
            commands::submit_review_comments,
            commands::merge_task,
            commands::open_task_workspace,
            commands::simulate_event,
            commands::list_memories,
            commands::create_memory,
            commands::update_memory,
            commands::archive_memory,
            commands::list_memory_archive,
            commands::restore_memory,
            commands::run_memory_sleep,
            commands::add_project_sql_guard,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Kerb application");
}

#[cfg(all(test, unix))]
#[test]
fn second_live_instance_cannot_reconcile_an_active_database() {
    let dir = std::env::temp_dir().join(protocol::new_id());
    let path = dir.join("kerb-live.db");
    let first = lock_live_db(&path).unwrap();
    let store = EventStore::open(&path).unwrap();
    assert!(store.get_bootstrap_state().unwrap().projects.is_empty());
    assert!(lock_live_db(&path).is_err());
    drop(store);
    drop(first);
    drop(lock_live_db(&path).expect("released database lock"));
    std::fs::remove_dir_all(dir).unwrap();
}

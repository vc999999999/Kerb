pub mod adapters;
pub mod attention;
pub mod commands;
pub mod coordinator;
pub mod event_hub;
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
        .join("kerb.db")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let db_path = resolve_db_path(app.handle());
            let store = Arc::new(EventStore::open(&db_path)?);
            let seeded = store.seed_demo_if_first_run()?;
            if !seeded {
                // M4.2: reconcile any tasks left in running/reviewing/queued from a previous crash/restart
                let _ = store.reconcile_interrupted_tasks();
            }

            let hub = Arc::new(EventHub::new(256));
            hub.attach_app(app.handle().clone());

            let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));

            app.manage(AppState {
                store,
                hub,
                runtime,
            });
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
            commands::cancel_task,
            commands::retry_task,
            commands::archive_task,
            commands::diff_checkpoint,
            commands::restore_checkpoint,
            commands::get_merge_safety,
            commands::save_review_comment,
            commands::delete_review_comment,
            commands::submit_review_comments,
            commands::merge_task,
            commands::open_task_workspace,
            commands::simulate_event,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Kerb application");
}

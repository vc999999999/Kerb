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

#[macro_export]
macro_rules! kerb_invoke_handler {
    ($($extra:path),* $(,)?) => {
        tauri::generate_handler![
            $($extra,)*
            $crate::commands::get_bootstrap_state,
            $crate::commands::get_runtime_status,
            $crate::commands::get_all_runtime_statuses,
            $crate::commands::get_global_settings,
            $crate::commands::update_global_settings,
            $crate::commands::update_coordinator_instructions,
            $crate::commands::update_project_adapter,
            $crate::commands::set_project_repo,
            $crate::commands::add_project,
            $crate::commands::quick_init_workspace,
            $crate::commands::remove_project,
            $crate::commands::scan_orphan_worktrees,
            $crate::commands::clean_orphan_worktrees,
            $crate::commands::get_task_live_diff,
            $crate::commands::send_coordinator_message,
            $crate::commands::confirm_dispatch_plan,
            $crate::commands::cancel_dispatch_plan,
            $crate::commands::compact_cold_events,
            $crate::commands::read_event_blob,
            $crate::commands::get_task_detail,
            $crate::commands::ack_task_alert,
            $crate::commands::toggle_task_mute,
            $crate::commands::create_task,
            $crate::commands::send_task_message,
            $crate::commands::resolve_decision,
            $crate::commands::steer_task,
            $crate::commands::steer_task_sampling,
            $crate::commands::list_autopilots,
            $crate::commands::create_autopilot,
            $crate::commands::toggle_autopilot,
            $crate::commands::delete_autopilot,
            $crate::commands::run_autopilot_now,
            $crate::commands::get_harness_dna,
            $crate::commands::list_harness_proposals,
            $crate::commands::create_harness_rule,
            $crate::commands::toggle_harness_rule,
            $crate::commands::delete_harness_rule,
            $crate::commands::resolve_harness_proposal,
            $crate::commands::probe_harness_proposal,
            $crate::commands::probe_verify_gate_command,
            $crate::commands::export_harness_dna,
            $crate::commands::cancel_task,
            $crate::commands::retry_task,
            $crate::commands::archive_task,
            $crate::commands::delete_task,
            $crate::commands::diff_checkpoint,
            $crate::commands::restore_checkpoint,
            $crate::commands::get_merge_safety,
            $crate::commands::save_review_comment,
            $crate::commands::delete_review_comment,
            $crate::commands::submit_review_comments,
            $crate::commands::merge_task,
            $crate::commands::open_task_workspace,
            $crate::commands::simulate_event,
            $crate::commands::list_memories,
            $crate::commands::create_memory,
            $crate::commands::update_memory,
            $crate::commands::archive_memory,
            $crate::commands::list_memory_archive,
            $crate::commands::restore_memory,
            $crate::commands::run_memory_sleep,
            $crate::commands::add_project_sql_guard,
        ]
    };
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
            let hub = Arc::new(EventHub::new(256));
            hub.attach_app(app.handle().clone(), !is_demo);

            let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
            let bridge_store = store.clone();
            let bridge_hub = hub.clone();
            let bridge_runtime = runtime.clone();

            let state = AppState::new(store, hub, runtime);
            let ap_store = state.store.clone();
            let autopilot = state.autopilot.clone();
            app.manage(state);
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
                    let mut interval = tokio::time::interval(std::time::Duration::from_secs(3600));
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
                                if let Err(error) = autopilot.run_scheduled(&ap).await {
                                    eprintln!("Autopilot {} failed: {error}", ap.id);
                                }
                            }
                        }
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(kerb_invoke_handler!(commands::pick_directory))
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

/// No command may run its body on the thread that handles IPC (the main thread in a real
/// app): git, directory walks and SQLite all go through the store, so "which thread touched
/// the store" is the property that matters. A plain `#[tauri::command]` fn runs inline on
/// the IPC thread and fails this test.
#[cfg(all(test, unix))]
#[test]
fn commands_never_touch_the_store_from_the_ipc_thread() {
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

    fn request(cmd: &str, args: serde_json::Value) -> tauri::webview::InvokeRequest {
        tauri::webview::InvokeRequest {
            cmd: cmd.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: "tauri://localhost".parse().unwrap(),
            body: tauri::ipc::InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        }
    }

    let store = std::sync::Arc::new(EventStore::demo().unwrap());
    let hub = std::sync::Arc::new(EventHub::new(32));
    let runtime = std::sync::Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
    let app = mock_builder()
        .manage(AppState::new(store.clone(), hub, runtime))
        .invoke_handler(kerb_invoke_handler!())
        .build(mock_context(noop_assets()))
        .unwrap();
    let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let ipc_thread = std::thread::current().id();

    // Lightweight (`#[tauri::command(async)]`) and heavy (`async fn` + `spawn_blocking`)
    // commands must both read the store off the IPC thread.
    let probes: [(&str, serde_json::Value); 3] = [
        ("get_global_settings", serde_json::json!({})),
        (
            "get_task_detail",
            serde_json::json!({ "taskId": "no-such-task" }),
        ),
        (
            "retry_task",
            serde_json::json!({ "taskId": "no-such-task" }),
        ),
    ];
    for (cmd, args) in probes {
        store.test_clear_thread_probe();
        let _ = get_ipc_response(&view, request(cmd, args));
        let touched = store.test_touched_threads();
        assert!(
            !touched.is_empty(),
            "{cmd}: expected the command to touch the store"
        );
        assert!(
            !touched.contains(&ipc_thread),
            "{cmd}: command body ran on the IPC thread {ipc_thread:?}"
        );
    }
}

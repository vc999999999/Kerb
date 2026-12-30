//! Line-oriented test transport. No network listener, production DB or real agent.
use kerb_lib::{
    adapters::runtime::RuntimeManager,
    commands::{self, AppState},
    event_hub::EventHub,
    store::EventStore,
};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead},
    sync::Arc,
};
use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

fn main() {
    let store = Arc::new(match std::env::args().nth(1).as_deref() {
        Some("demo") => EventStore::demo().unwrap(),
        Some("live") => EventStore::open_with_blobs(
            std::path::Path::new(":memory:"),
            kerb_lib::store::blobs::default_blobs_dir(),
        )
        .unwrap(),
        _ => panic!("expected demo or live"),
    });
    let hub = Arc::new(EventHub::new(128));
    let mut events = hub.subscribe();
    let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
    let app = mock_builder()
        .manage(AppState {
            store,
            hub,
            runtime,
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap_state,
            commands::get_runtime_status,
            commands::get_all_runtime_statuses,
            commands::update_global_settings,
            commands::get_task_detail,
            commands::ack_task_alert,
            commands::toggle_task_mute,
            commands::simulate_event,
            commands::send_coordinator_message,
            commands::resolve_decision,
            commands::steer_task,
            commands::steer_task_sampling,
            commands::list_autopilots,
            commands::create_autopilot,
            commands::toggle_autopilot,
            commands::delete_autopilot,
            commands::run_autopilot_now,
            commands::add_project,
            commands::quick_init_workspace,
            commands::remove_project,
            commands::get_task_live_diff,
            commands::scan_orphan_worktrees,
            commands::get_merge_safety,
            commands::merge_task,
            commands::retry_task,
            commands::confirm_dispatch_plan,
            commands::cancel_task,
            commands::open_task_workspace,
            commands::save_review_comment,
            commands::submit_review_comments,
            commands::archive_task,
            commands::delete_task,
            commands::list_memories,
            commands::create_memory,
            commands::update_memory,
            commands::archive_memory,
            commands::list_memory_archive,
            commands::restore_memory,
            commands::run_memory_sleep,
            commands::add_project_sql_guard
        ])
        .build(mock_context(noop_assets()))
        .unwrap();
    let view = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    for raw in io::stdin().lock().lines().map_while(Result::ok) {
        let req: Value = serde_json::from_str(&raw).unwrap();
        let response = get_ipc_response(
            &view,
            tauri::webview::InvokeRequest {
                cmd: req["cmd"].as_str().unwrap().into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "tauri://localhost".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(req["args"].clone()),
                headers: Default::default(),
                invoke_key: INVOKE_KEY.to_string(),
            },
        );
        let mut result = match response {
            Ok(body) => json!({"data":body.deserialize::<Value>().unwrap()}),
            Err(e) => json!({"error":e}),
        };
        let mut batch = Vec::new();
        while let Ok(event) = events.try_recv() {
            batch.push(event);
        }
        result["events"] = json!(batch);
        println!("{result}");
    }
}

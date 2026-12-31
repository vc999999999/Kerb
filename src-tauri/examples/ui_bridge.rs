//! Line-oriented test transport. No network listener, production DB or real agent.
use kerb_lib::{
    adapters::runtime::RuntimeManager,
    commands::AppState,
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
        .manage(AppState::new(store, hub, runtime))
        .invoke_handler(kerb_lib::kerb_invoke_handler!())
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

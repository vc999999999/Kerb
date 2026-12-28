use crate::protocol::HubEnvelope;
use std::sync::Mutex;
use tauri::{Emitter, Manager};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::broadcast;

pub const HARNESS_EVENT_CHANNEL: &str = "kerb://harness-event";
pub const FOCUS_TASK_CHANNEL: &str = "kerb://focus-task";

pub struct EventHub {
    tx: broadcast::Sender<HubEnvelope>,
    app: Mutex<Option<(tauri::AppHandle, bool)>>,
}

impl EventHub {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity);
        Self {
            tx,
            app: Mutex::new(None),
        }
    }

    pub fn attach_app(&self, handle: tauri::AppHandle, notify: bool) {
        if let Ok(mut guard) = self.app.lock() {
            *guard = Some((handle, notify));
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HubEnvelope> {
        self.tx.subscribe()
    }

    pub fn emit_focus_task(&self, task_id: &str) {
        if let Ok(guard) = self.app.lock() {
            if let Some((app, _)) = guard.as_ref() {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.unminimize();
                    let _ = win.show();
                    let _ = win.set_focus();
                }
                let _ = app.emit(FOCUS_TASK_CHANNEL, task_id);
            }
        }
    }

    pub fn publish(&self, envelope: HubEnvelope) {
        let _ = self.tx.send(envelope.clone());
        if let Ok(guard) = self.app.lock() {
            if let Some((app, notify)) = guard.as_ref() {
                let _ = app.emit(HARNESS_EVENT_CHANNEL, &envelope);

                // Strictly enforces M4.1 OS notification discipline:
                // Only `envelope.toast` (already filtered to blocked/failed & unmuted)
                // AND only when the main window is NOT currently focused.
                if let Some(toast) = envelope.toast.as_ref() {
                    let is_focused = app
                        .get_webview_window("main")
                        .and_then(|w| w.is_focused().ok())
                        .unwrap_or(false);
                    if *notify && !is_focused {
                        let _ = app
                            .notification()
                            .builder()
                            .title(format!("KERB // {} · {}", toast.tag, toast.title))
                            .body(&toast.summary)
                            .show();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{new_id, now_rfc3339, EventKind, EventSource, HarnessEvent};
    use serde_json::json;

    #[test]
    fn event_hub_broadcasts_envelope() {
        let hub = EventHub::new(16);
        let mut rx = hub.subscribe();

        let event = HarnessEvent {
            event_id: new_id(),
            seq: 7,
            task_id: None,
            project_id: new_id(),
            timestamp: now_rfc3339(),
            source: EventSource::Coordinator,
            kind: EventKind::Message,
            payload: json!({ "role": "bot", "text": "hello" }),
        };
        let env = HubEnvelope {
            event: event.clone(),
            task: None,
            toast: None,
        };
        hub.publish(env);

        let received = rx.try_recv().expect("should receive published envelope");
        assert_eq!(received.event.event_id, event.event_id);
        assert_eq!(received.event.seq, 7);
    }
}

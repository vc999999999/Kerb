//! Manages active headless task turns across registered `AgentAdapter` implementations
//! (`opencode`, `claude_code`, `codex`), plus permission oneshot waiters, Vault Guard
//! task-scoped approvals, and cancellation.

use crate::adapters::{
    AdapterRunContext, AgentAdapter,
    claude_code::ClaudeCodeAdapter,
    codex::CodexAdapter,
    normalize_adapter_kind,
    opencode_acp::{AcpSpawnConfig, OpencodeAcpAdapter},
};
use crate::event_hub::EventHub;
use crate::protocol::Task;
use crate::security::vault_guard;
use crate::store::EventStore;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

pub struct RuntimeManager {
    store: Arc<EventStore>,
    hub: Arc<EventHub>,
    adapters: HashMap<&'static str, Arc<dyn AgentAdapter>>,
    active_tasks: Arc<Mutex<HashMap<String, mpsc::Sender<()>>>>,
    pending_decisions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
    vault_approvals: Arc<vault_guard::VaultApprovals>,
}

impl RuntimeManager {
    pub fn new(store: Arc<EventStore>, hub: Arc<EventHub>) -> Self {
        let mut adapters: HashMap<&'static str, Arc<dyn AgentAdapter>> = HashMap::new();
        let opencode: Arc<dyn AgentAdapter> = Arc::new(OpencodeAcpAdapter);
        let claude: Arc<dyn AgentAdapter> = Arc::new(ClaudeCodeAdapter);
        let codex: Arc<dyn AgentAdapter> = Arc::new(CodexAdapter);
        adapters.insert(opencode.kind(), opencode);
        adapters.insert(claude.kind(), claude);
        adapters.insert(codex.kind(), codex);

        Self {
            store,
            hub,
            adapters,
            active_tasks: Arc::new(Mutex::new(HashMap::new())),
            pending_decisions: Arc::new(Mutex::new(HashMap::new())),
            vault_approvals: Arc::new(vault_guard::VaultApprovals::default()),
        }
    }

    pub fn adapter(&self, kind: &str) -> Option<Arc<dyn AgentAdapter>> {
        self.adapters.get(normalize_adapter_kind(kind)).cloned()
    }

    pub fn is_task_running(&self, task_id: &str) -> bool {
        self.active_tasks
            .lock()
            .map(|m| m.contains_key(task_id))
            .unwrap_or(false)
    }

    pub fn allow_vault_rule_for_task(&self, task_id: &str, rule_key: &str) {
        self.vault_approvals.allow_for_task(task_id, rule_key);
    }

    pub fn spawn_task_turn(
        &self,
        task: Task,
        prompt: String,
        spawn_override: Option<AcpSpawnConfig>,
    ) -> bool {
        let settings = self.store.get_global_settings();
        let adapter_kind = normalize_adapter_kind(&task.adapter_kind);
        let Some(adapter) = self.adapter(adapter_kind) else {
            return false;
        };
        let wt = crate::worktree::expand_tilde(&task.worktree_path);

        let Some(spawn) = spawn_override.or_else(|| {
            let override_path = match adapter_kind {
                "claude_code" => (!settings.claude_bin.trim().is_empty())
                    .then_some(settings.claude_bin.as_str()),
                "codex" => (!settings.codex_bin.trim().is_empty())
                    .then_some(settings.codex_bin.as_str()),
                _ => (!settings.opencode_bin.trim().is_empty())
                    .then_some(settings.opencode_bin.as_str()),
            };
            let bin = adapter.probe_binary(override_path)?;
            Some(adapter.build_spawn(
                bin,
                wt,
                &prompt,
                task.session_id.as_deref(),
                &task.project_id,
                &settings,
            ))
        }) else {
            return false;
        };

        let (cancel_tx, cancel_rx) = mpsc::channel(1);
        let task_id = task.id.clone();
        if let Ok(mut map) = self.active_tasks.lock() {
            if map.contains_key(&task_id) {
                return false;
            }
            map.insert(task_id.clone(), cancel_tx);
        }

        let ctx = AdapterRunContext {
            task,
            prompt,
            spawn,
            store: self.store.clone(),
            hub: self.hub.clone(),
            pending_decisions: self.pending_decisions.clone(),
            vault_approvals: self.vault_approvals.clone(),
            cancel_rx,
        };
        let active_tasks = self.active_tasks.clone();

        tokio::spawn(async move {
            let _ = adapter.run_turn(ctx).await;
            if let Ok(mut map) = active_tasks.lock() {
                map.remove(&task_id);
            }
        });
        true
    }

    /// Wakes a waiting ACP `session/request_permission` request with the user's selected option.
    pub fn resolve_decision(&self, card_id: &str, action_id: &str) -> bool {
        let sender = self
            .pending_decisions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(card_id));
        if let Some(tx) = sender {
            let outcome = if action_id == "cancel" {
                None
            } else {
                Some(action_id.to_string())
            };
            tx.send(outcome).is_ok()
        } else {
            false
        }
    }

    pub fn cancel_task(&self, task_id: &str) -> bool {
        let tx = self
            .active_tasks
            .lock()
            .ok()
            .and_then(|mut map| map.remove(task_id));
        if let Some(sender) = tx {
            let _ = sender.try_send(());
            true
        } else {
            false
        }
    }
}

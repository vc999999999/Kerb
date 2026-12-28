//! Unified `AgentAdapter` trait, OpenCode ACP / Claude Code / Codex adapters,
//! graceful UNIX signal termination, and `RuntimeManager`.

pub mod claude_code;
pub mod codex;
pub mod opencode_acp;
pub mod runtime;

use crate::adapters::opencode_acp::AcpSpawnConfig;
use crate::attention::evaluate_toast;
use crate::coordinator;
use crate::event_hub::EventHub;
use crate::protocol::{
    EventKind, EventSource, GlobalSettings, HubEnvelope, NewEvent, Task, new_id,
};
use crate::quota::QuotaBreach;
use crate::security::vault_guard::VaultApprovals;
use crate::store::EventStore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdapterCapabilities {
    pub adapter_kind: String,
    pub supports_acp: bool,
    pub supports_session_resume: bool,
    pub supports_permission_prompts: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TurnOutcome {
    pub halted_by_guard: bool,
    pub cancelled: bool,
}

pub struct AdapterRunContext {
    pub task: Task,
    pub prompt: String,
    pub spawn: AcpSpawnConfig,
    pub store: Arc<EventStore>,
    pub hub: Arc<EventHub>,
    pub pending_decisions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
    pub vault_approvals: Arc<VaultApprovals>,
    pub cancel_rx: mpsc::Receiver<()>,
}

#[async_trait::async_trait]
pub trait AgentAdapter: Send + Sync {
    /// Adapter identifier: `"opencode"` | `"claude_code"` | `"codex"`
    fn kind(&self) -> &'static str;

    fn capabilities(&self) -> AdapterCapabilities;

    /// Probes host binary (with optional user override) for LIVE/DEMO detection.
    fn probe_binary(&self, override_path: Option<&str>) -> Option<PathBuf>;

    /// Builds process spawn config including cache env & optional macOS sandbox wrapper.
    fn build_spawn(
        &self,
        binary: PathBuf,
        worktree_path: PathBuf,
        prompt: &str,
        session_id: Option<&str>,
        project_id: &str,
        settings: &GlobalSettings,
    ) -> AcpSpawnConfig;

    /// Runs or resumes one headless task turn, translating native CLI events onto EventStore/EventHub.
    async fn run_turn(&self, ctx: AdapterRunContext) -> Result<TurnOutcome, String>;
}

/// Sends a graceful UNIX signal (`SIGINT` / `SIGTERM`), waits up to 2s for exit,
/// then falls back to `SIGKILL` (`child.kill()`) if the process does not terminate.
pub async fn terminate_child_with_signal(child: &mut tokio::process::Child, sig: i32) {
    #[cfg(unix)]
    {
        if let Some(pid) = child.id() {
            unsafe {
                libc::kill(pid as i32, sig);
            }
            if tokio::time::timeout(std::time::Duration::from_secs(2), child.wait())
                .await
                .is_ok()
            {
                return;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = sig;
    let _ = child.kill().await;
}

fn format_bytes_human_short(bytes: i64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else if mb >= 1.0 {
        format!("{:.0} MB", mb)
    } else {
        format!("{:.0} KB", (bytes as f64 / 1024.0).max(0.0))
    }
}

/// Emits a unified `DecisionRequired` card when any `QuotaBreach` (disk, timeout, or consecutive errors) trips.
pub fn emit_quota_breach_card(store: &EventStore, hub: &EventHub, task: &Task, breach: QuotaBreach) {
    let card_id = new_id();
    let payload = match breach {
        QuotaBreach::DiskLimitExceeded {
            delta_bytes,
            limit_bytes,
            top_dirs,
        } => {
            let dirs_text = top_dirs
                .iter()
                .map(|(n, b)| format!("  {n:<22} {}", format_bytes_human_short(*b)))
                .collect::<Vec<_>>()
                .join("\n");
            let ctx = if dirs_text.is_empty() {
                "无法读取主要占用目录".to_string()
            } else {
                format!("主要占用来源:\n{dirs_text}")
            };
            json!({
                "card_id": card_id,
                "kind": "quota",
                "summary": format!(
                    "Worktree 磁盘增量已达 {}（超出当前配额上限 {}），Harness 已暂停子进程。",
                    format_bytes_human_short(delta_bytes),
                    format_bytes_human_short(limit_bytes)
                ),
                "context_preview": ctx,
                "actions": [
                    { "id": "expand", "label": "批准 +1GB", "key": "Y", "style": "primary" },
                    { "id": "clean", "label": "清理旧缓存并继续", "key": "E", "style": "" },
                    { "id": "reject", "label": "拒绝并换方案", "key": "N", "style": "ghost" }
                ]
            })
        }
        QuotaBreach::CommandTimeout {
            tool,
            elapsed_secs,
            limit_secs,
        } => json!({
            "card_id": card_id,
            "kind": "quota",
            "summary": format!("单命令运行已达 {elapsed_secs}s（超出 {limit_secs}s 超时阈值），已自动中止。"),
            "context_preview": format!("超时工具/命令: {tool}"),
            "actions": [
                { "id": "retry", "label": "继续重试", "key": "Y", "style": "primary" },
                { "id": "abort", "label": "中止任务", "key": "N", "style": "ghost" }
            ]
        }),
        QuotaBreach::ConsecutiveErrors {
            count,
            max_errors,
            summaries,
        } => json!({
            "card_id": card_id,
            "kind": "error",
            "summary": format!("连续 {count}/{max_errors} 次工具报错，熔断器已触发。"),
            "context_preview": summaries.join("\n"),
            "actions": [
                { "id": "retry", "label": "重置计数并继续", "key": "Y", "style": "primary" },
                { "id": "abort", "label": "中止任务", "key": "N", "style": "ghost" }
            ]
        }),
    };

    if let Ok((event, updated)) = store.append_event(NewEvent {
        task_id: Some(task.id.clone()),
        project_id: task.project_id.clone(),
        source: EventSource::Harness,
        kind: EventKind::DecisionRequired,
        payload,
    }) {
        let toast = evaluate_toast(&event, updated.as_ref());
        hub.publish(HubEnvelope {
            event: event.clone(),
            task: updated.clone(),
            toast,
        });
        coordinator::report_task_transition(store, hub, &event, updated.as_ref());
    }
}

pub fn normalize_adapter_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude_code" | "claude-code" => "claude_code",
        "codex" => "codex",
        _ => "opencode",
    }
}

pub fn resolve_named_binary(
    override_bin: Option<&str>,
    env_var: &str,
    names: &[&str],
) -> Option<PathBuf> {
    if let Some(raw) = override_bin {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let p = crate::worktree::expand_tilde(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Ok(custom) = std::env::var(env_var) {
        let p = crate::worktree::expand_tilde(&custom);
        if p.is_file() {
            return Some(p);
        }
    }
    for name in names {
        for user_prefix in ["~/.opencode/bin", "~/.local/bin", "~/.npm-global/bin"] {
            let candidate = crate::worktree::expand_tilde(&format!("{user_prefix}/{name}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if let Ok(path_env) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_env) {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        for prefix in ["/opt/homebrew/bin", "/usr/local/bin"] {
            let candidate = PathBuf::from(prefix).join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

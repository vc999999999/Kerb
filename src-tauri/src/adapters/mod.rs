//! Unified `AgentAdapter` trait, OpenCode ACP / Claude Code / Codex adapters,
//! graceful UNIX signal termination, and `RuntimeManager`.

pub mod claude_code;
pub mod codex;
pub mod cursor;
pub mod opencode_acp;
pub mod pi_cli;
mod process;
pub mod runtime;
mod turn;

use crate::adapters::opencode_acp::AcpSpawnConfig;
use crate::attention::evaluate_toast;
use crate::coordinator;
use crate::event_hub::EventHub;
use crate::protocol::{
    new_id, EventKind, EventSource, GlobalSettings, HubEnvelope, NewEvent, Task,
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
    pub rework_prompt: Option<String>,
}

pub struct AdapterRunContext {
    pub task: Task,
    pub prompt: String,
    pub spawn: AcpSpawnConfig,
    pub store: Arc<EventStore>,
    pub hub: Arc<EventHub>,
    pub pending_decisions: Arc<Mutex<HashMap<String, oneshot::Sender<Option<String>>>>>,
    pub vault_approvals: Arc<VaultApprovals>,
    pub sampling: runtime::Sampling,
    pub cancel_rx: mpsc::Receiver<()>,
    pub steer_rx: mpsc::Receiver<String>,
    pub verify_rework_remaining: u8,
    pub verify_rework_round: u8,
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
pub fn emit_quota_breach_card(
    store: &EventStore,
    hub: &EventHub,
    task: &Task,
    breach: QuotaBreach,
) {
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

    emit_event(
        store,
        hub,
        NewEvent {
            task_id: Some(task.id.clone()),
            project_id: task.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::DecisionRequired,
            payload,
        },
    );
}

fn emit_event(store: &EventStore, hub: &EventHub, new_ev: NewEvent) {
    if let Ok((event, task)) = store.append_event(new_ev) {
        let toast = evaluate_toast(&event, task.as_ref());
        hub.publish(HubEnvelope {
            event: event.clone(),
            task: task.clone(),
            toast,
        });
        coordinator::report_task_transition(store, hub, &event, task.as_ref());
    }
}

pub fn normalize_adapter_kind(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "claude" | "claude_code" | "claude-code" => "claude_code",
        "codex" => "codex",
        "cursor" | "cursor-agent" | "cursor_agent" => "cursor",
        "pi" => "pi",
        _ => "opencode",
    }
}

pub fn resolve_gemini_binary() -> Option<PathBuf> {
    resolve_named_binary(None, "KERB_GEMINI_BIN", &["gemini"])
}

pub fn resolve_named_binary(
    override_bin: Option<&str>,
    env_var: &str,
    names: &[&str],
) -> Option<PathBuf> {
    fn executable(path: PathBuf) -> Option<PathBuf> {
        if !path.is_absolute() {
            return None;
        }
        let meta = path.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
        // Keep launcher symlinks intact. Some shims select their tool by argv[0].
        Some(path)
    }
    let env = std::env::var(env_var).ok();
    if let Some(custom) = override_bin
        .filter(|s| !s.trim().is_empty())
        .or(env.as_deref())
    {
        return executable(crate::worktree::expand_tilde(custom));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs =
        ["~/.opencode/bin", "~/.local/bin", "~/.npm-global/bin"].map(crate::worktree::expand_tilde);
    for name in names {
        for dir in dirs
            .iter()
            .cloned()
            .chain(std::env::split_paths(&path))
            .chain(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from))
        {
            if let Some(bin) = executable(dir.join(name)) {
                return Some(bin);
            }
        }
    }
    None
}

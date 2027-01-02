use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

pub fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

pub fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,
    Running,
    Blocked,
    Failed,
    Done,
    Reviewing,
    Merged,
    Archived,
    Deleted,
}

impl TaskState {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskState::Queued => "queued",
            TaskState::Running => "running",
            TaskState::Blocked => "blocked",
            TaskState::Failed => "failed",
            TaskState::Done => "done",
            TaskState::Reviewing => "reviewing",
            TaskState::Merged => "merged",
            TaskState::Archived => "archived",
            TaskState::Deleted => "deleted",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "queued" => TaskState::Queued,
            "running" => TaskState::Running,
            "blocked" => TaskState::Blocked,
            "failed" => TaskState::Failed,
            "done" => TaskState::Done,
            "reviewing" => TaskState::Reviewing,
            "merged" => TaskState::Merged,
            "archived" => TaskState::Archived,
            "deleted" => TaskState::Deleted,
            _ => TaskState::Queued,
        }
    }

    pub fn is_active_background(self) -> bool {
        matches!(
            self,
            TaskState::Queued | TaskState::Running | TaskState::Reviewing
        )
    }

    pub fn is_hidden_archive(self) -> bool {
        matches!(
            self,
            TaskState::Merged | TaskState::Archived | TaskState::Deleted
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedKind {
    Permission,
    Question,
    Quota,
    Error,
}

impl BlockedKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BlockedKind::Permission => "permission",
            BlockedKind::Question => "question",
            BlockedKind::Quota => "quota",
            BlockedKind::Error => "error",
        }
    }

    pub fn from_db(s: &str) -> Option<Self> {
        match s {
            "permission" => Some(BlockedKind::Permission),
            "question" => Some(BlockedKind::Question),
            "quota" => Some(BlockedKind::Quota),
            "error" => Some(BlockedKind::Error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventSource {
    AdapterOpencode,
    Harness,
    Coordinator,
    User,
    Other(String),
}

impl EventSource {
    pub fn as_str(&self) -> &str {
        match self {
            EventSource::AdapterOpencode => "adapter:opencode",
            EventSource::Harness => "harness",
            EventSource::Coordinator => "coordinator",
            EventSource::User => "user",
            EventSource::Other(s) => s.as_str(),
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "adapter:opencode" => EventSource::AdapterOpencode,
            "harness" => EventSource::Harness,
            "coordinator" => EventSource::Coordinator,
            "user" => EventSource::User,
            other => EventSource::Other(other.to_string()),
        }
    }
}

impl Serialize for EventSource {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for EventSource {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Ok(EventSource::from_db(&s))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    StateChanged,
    ToolCallBatch,
    Message,
    DecisionRequired,
    DecisionResolved,
    CheckpointCreated,
    AcceptanceReady,
    ReviewCommentsSent,
    QuotaWarning,
    Error,
    CrashRecovered,
    PlanProposed,
    PlanConfirmed,
    ConflictDetected,
    BlobOffloaded,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::StateChanged => "state_changed",
            EventKind::ToolCallBatch => "tool_call_batch",
            EventKind::Message => "message",
            EventKind::DecisionRequired => "decision_required",
            EventKind::DecisionResolved => "decision_resolved",
            EventKind::CheckpointCreated => "checkpoint_created",
            EventKind::AcceptanceReady => "acceptance_ready",
            EventKind::ReviewCommentsSent => "review_comments_sent",
            EventKind::QuotaWarning => "quota_warning",
            EventKind::Error => "error",
            EventKind::CrashRecovered => "crash_recovered",
            EventKind::PlanProposed => "plan_proposed",
            EventKind::PlanConfirmed => "plan_confirmed",
            EventKind::ConflictDetected => "conflict_detected",
            EventKind::BlobOffloaded => "blob_offloaded",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "state_changed" => EventKind::StateChanged,
            "tool_call_batch" => EventKind::ToolCallBatch,
            "message" => EventKind::Message,
            "decision_required" => EventKind::DecisionRequired,
            "decision_resolved" => EventKind::DecisionResolved,
            "checkpoint_created" => EventKind::CheckpointCreated,
            "acceptance_ready" => EventKind::AcceptanceReady,
            "review_comments_sent" => EventKind::ReviewCommentsSent,
            "quota_warning" => EventKind::QuotaWarning,
            "error" => EventKind::Error,
            "crash_recovered" => EventKind::CrashRecovered,
            "plan_proposed" => EventKind::PlanProposed,
            "plan_confirmed" => EventKind::PlanConfirmed,
            "conflict_detected" => EventKind::ConflictDetected,
            "blob_offloaded" => EventKind::BlobOffloaded,
            _ => EventKind::Message,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub repo_path: String,
    pub default_branch: String,
    pub coordinator_instructions: String,
    #[serde(default)]
    pub adapter_override: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub state: TaskState,
    pub blocked_kind: Option<BlockedKind>,
    pub stage: String,
    pub worktree_path: String,
    pub branch_name: String,
    pub adapter_kind: String,
    #[serde(default)]
    pub task_template: Option<String>,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    #[serde(default)]
    pub squad_role: Option<String>,
    #[serde(default)]
    pub base_ref: Option<String>,
    #[serde(default)]
    pub squad_phase: Option<String>,
    pub session_id: Option<String>,
    #[serde(default)]
    pub last_error_summary: Option<String>,
    pub quota_disk_limit_bytes: i64,
    pub quota_timeout_secs: i64,
    pub quota_max_errors: i64,
    pub disk_usage_bytes: i64,
    pub unread_alert: bool,
    pub muted: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessEvent {
    pub event_id: String,
    pub seq: i64,
    pub task_id: Option<String>,
    pub project_id: String,
    pub timestamp: String,
    pub source: EventSource,
    pub kind: EventKind,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Checkpoint {
    pub id: String,
    pub task_id: String,
    pub label: String,
    pub git_tree_oid: String,
    pub session_anchor: Option<String>,
    pub changed_files_count: i64,
    pub disk_delta_bytes: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewComment {
    pub id: String,
    pub task_id: String,
    pub file_path: String,
    pub line_number: i64,
    pub side: String,
    pub body: String,
    pub status: String,
    pub created_at: String,
}

// --- Typed Card Payloads ---

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangedFileStat {
    pub path: String,
    pub added: i64,
    pub deleted: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffLineItem {
    pub num: i64,
    /// "ctx" | "add" | "del" | "hunk"
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffFileSnapshot {
    pub path: String,
    pub added: i64,
    pub deleted: i64,
    pub lines: Vec<DiffLineItem>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub omitted_lines: usize,
    #[serde(default)]
    pub is_binary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewCommentEntry {
    pub id: String,
    pub path: String,
    pub line: i64,
    pub side: String,
    pub body: String,
}

// --- Frontend / EventHub DTOs ---

fn default_adapter_name() -> String {
    "opencode".to_string()
}

fn default_true() -> bool {
    true
}

fn default_cargo_strategy() -> String {
    "shared".to_string()
}

fn default_workspace_mode() -> String {
    "worktree".to_string()
}

fn default_permission_policy() -> String {
    "guardrail".to_string()
}

// Missing fields must never make the whole settings blob unreadable: a parse failure
// would otherwise fall back to defaults and get persisted over the user's real values.
fn default_model_label() -> String {
    "全局统一配置 (OpenCode CLI 默认)".to_string()
}

fn default_disk_limit_mb() -> i64 {
    1024
}

fn default_timeout_secs() -> i64 {
    600
}

fn default_max_errors() -> i64 {
    3
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppMode {
    Live,
    Demo,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlobalSettings {
    #[serde(default = "default_model_label")]
    pub model_label: String,
    #[serde(default)]
    pub opencode_bin: String,
    #[serde(default = "default_disk_limit_mb")]
    pub default_disk_limit_mb: i64,
    #[serde(default = "default_timeout_secs")]
    pub default_timeout_secs: i64,
    #[serde(default = "default_max_errors")]
    pub default_max_errors: i64,
    #[serde(default = "default_adapter_name")]
    pub default_adapter: String,
    #[serde(default)]
    pub claude_bin: String,
    #[serde(default)]
    pub codex_bin: String,
    #[serde(default)]
    pub cursor_bin: String,
    #[serde(default)]
    pub pi_bin: String,
    #[serde(default = "default_true")]
    pub share_package_caches: bool,
    #[serde(default = "default_cargo_strategy")]
    pub cargo_target_strategy: String,
    #[serde(default)]
    pub macos_sandbox_enabled: bool,
    #[serde(default)]
    pub custom_vault_patterns: Vec<String>,
    /// "worktree" (isolated per task) | "direct" (shared main checkout for single tasks, auto-worktree on parallel)
    #[serde(default = "default_workspace_mode")]
    pub default_workspace_mode: String,
    /// Trusted executable path run without a shell inside a newly created worktree (receives KERB_ROOT_PATH / KERB_WORKTREE_PATH)
    #[serde(default)]
    pub worktree_setup_command: String,
    /// "guardrail" (auto-approve safe worktree ops, block VaultGuard risks) | "strict" (prompt all) | "bypass" (auto-approve all)
    #[serde(default = "default_permission_policy")]
    pub permission_policy: String,
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut out: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn format_bytes_short(bytes: i64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.2} GB", mb / 1024.0)
    } else if mb >= 1.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.0} KB", (bytes as f64 / 1024.0).max(0.0))
    }
}

impl GlobalSettings {
    pub fn adapter_bin(&self, kind: &str) -> Option<&str> {
        let raw = match kind.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude_code" | "claude-code" => &self.claude_bin,
            "codex" => &self.codex_bin,
            "cursor" | "cursor-agent" | "cursor_agent" => &self.cursor_bin,
            "pi" | "pi_cli" | "pi-cli" => &self.pi_bin,
            "opencode" | "opencode_acp" | "opencode-acp" => &self.opencode_bin,
            _ => return None,
        };
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    }
}

impl Default for GlobalSettings {
    fn default() -> Self {
        Self {
            model_label: default_model_label(),
            opencode_bin: String::new(),
            default_disk_limit_mb: default_disk_limit_mb(),
            default_timeout_secs: default_timeout_secs(),
            default_max_errors: default_max_errors(),
            default_adapter: default_adapter_name(),
            claude_bin: String::new(),
            codex_bin: String::new(),
            cursor_bin: String::new(),
            pi_bin: String::new(),
            share_package_caches: true,
            cargo_target_strategy: default_cargo_strategy(),
            macos_sandbox_enabled: false,
            custom_vault_patterns: Vec::new(),
            default_workspace_mode: default_workspace_mode(),
            worktree_setup_command: String::new(),
            permission_policy: default_permission_policy(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionGrant {
    pub id: String,
    pub task_id: String,
    pub scope: String, // "once" | "task_session"
    pub rule_pattern: String,
    pub granted_at: String,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanTaskItem {
    pub id: String,
    pub title: String,
    pub prompt: String,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub adapter_kind: Option<String>,
    #[serde(default)]
    pub scope_hint: String,
    pub disk_limit_mb: i64,
    pub timeout_secs: i64,
    pub max_errors: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlanPreviewPayload {
    pub plan_id: String,
    pub original_prompt: String,
    pub status: String,
    pub items: Vec<PlanTaskItem>,
    #[serde(default)]
    pub conflict_notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactionReport {
    pub compacted_events: usize,
    pub saved_bytes: usize,
    pub retention_days: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: String,
    pub project_id: Option<String>,
    pub category: String,
    pub durability: String,
    pub content: String,
    pub tags: Vec<String>,
    pub source: String,
    pub importance: f64,
    pub access_count: i64,
    pub source_task_id: Option<String>,
    pub origin_time: String,
    pub expires_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryArchiveItem {
    pub id: String,
    pub original_id: String,
    pub project_id: Option<String>,
    pub category: String,
    pub durability: String,
    pub content: String,
    pub tags: Vec<String>,
    pub source: String,
    pub importance: f64,
    pub access_count: i64,
    pub source_task_id: Option<String>,
    pub origin_time: String,
    pub original_created_at: String,
    pub original_updated_at: String,
    pub archived_at: String,
    pub archived_reason: String,
    pub merged_into: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryCreateInput {
    pub project_id: Option<String>,
    pub category: Option<String>,
    pub durability: Option<String>,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    pub source: Option<String>,
    pub importance: Option<f64>,
    pub source_task_id: Option<String>,
    pub origin_time: Option<String>,
    pub expires_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryUpdateInput {
    pub content: String,
    pub category: Option<String>,
    pub durability: Option<String>,
    pub tags: Option<Vec<String>>,
    pub importance: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySleepReport {
    pub archived_expired: usize,
    pub archived_duplicates: usize,
    pub purged_archive: usize,
    pub remaining_active: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExperienceSuggestion {
    pub lesson_id: String,
    pub trigger_kind: String,
    pub trigger_label: String,
    pub what_failed: String,
    pub what_worked: String,
    pub suggested_memory: String,
    pub suggested_category: String,
    #[serde(default)]
    pub suggested_guard_pattern: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapState {
    pub mode: AppMode,
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    pub coordinator_events: Vec<HarnessEvent>,
    pub global_settings: GlobalSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskDetail {
    pub task: Task,
    pub events: Vec<HarnessEvent>,
    pub checkpoints: Vec<Checkpoint>,
    pub review_comments: Vec<ReviewComment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToastAlert {
    pub id: String,
    pub task_id: String,
    pub tag: String,
    pub title: String,
    pub summary: String,
    pub kind: BlockedKind,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HubEnvelope {
    pub event: HarnessEvent,
    pub task: Option<Task>,
    pub toast: Option<ToastAlert>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Autopilot {
    pub id: String,
    pub project_id: String,
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub adapter_override: Option<String>,
    #[serde(default)]
    pub precheck_command: Option<String>,
    #[serde(default)]
    pub last_precheck_status: Option<String>,
    pub interval_minutes: i64,
    pub enabled: bool,
    #[serde(default)]
    pub last_run_at: Option<String>,
    pub next_run_at: String,
    #[serde(default)]
    pub last_task_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutopilotCreateInput {
    pub project_id: String,
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub adapter_override: Option<String>,
    #[serde(default)]
    pub precheck_command: Option<String>,
    pub interval_minutes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessRule {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub pattern: String,
    pub value: String,
    pub enabled: bool,
    pub hit_count: i64,
    #[serde(default)]
    pub last_hit_at: Option<String>,
    pub source: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessRuleCreateInput {
    pub project_id: String,
    pub kind: String,
    pub pattern: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessProposal {
    pub id: String,
    pub project_id: String,
    pub kind: String,
    pub pattern: String,
    pub value: String,
    pub title: String,
    pub rationale: String,
    pub evidence_count: i64,
    pub status: String,
    pub probe_status: String,
    pub probe_output: String,
    pub created_at: String,
    #[serde(default)]
    pub resolved_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessProposalCreateInput {
    pub project_id: String,
    pub kind: String,
    pub pattern: String,
    #[serde(default)]
    pub value: String,
    pub title: String,
    pub rationale: String,
    #[serde(default)]
    pub evidence_count: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRouteStat {
    pub project_id: String,
    pub scope_tag: String,
    pub adapter_kind: String,
    pub merged_count: i64,
    pub first_pass_count: i64,
    pub rework_count: i64,
    pub failed_count: i64,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessDnaSnapshot {
    pub project_id: String,
    pub rules: Vec<HarnessRule>,
    pub proposals: Vec<HarnessProposal>,
    pub route_stats: Vec<AgentRouteStat>,
    #[serde(default)]
    pub control_sock_path: Option<String>,
    pub control_sock_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyGateReport {
    pub command: String,
    pub passed: bool,
    pub exit_code: i32,
    pub output_tail: String,
    pub rework_round: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProbeResult {
    pub passed: bool,
    pub exit_code: i32,
    pub output_tail: String,
}

#[derive(Debug, Clone)]
pub struct NewEvent {
    pub task_id: Option<String>,
    pub project_id: String,
    pub source: EventSource,
    pub kind: EventKind,
    pub payload: Value,
}

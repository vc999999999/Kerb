export type AdapterKind = "opencode" | "claude_code" | "codex" | "cursor" | "pi";

export type TaskState =
  | "queued"
  | "running"
  | "blocked"
  | "failed"
  | "done"
  | "reviewing"
  | "merged"
  | "archived"
  | "deleted";

export type BlockedKind = "permission" | "question" | "quota" | "error";

type EventKind =
  | "state_changed"
  | "tool_call_batch"
  | "message"
  | "decision_required"
  | "decision_resolved"
  | "checkpoint_created"
  | "acceptance_ready"
  | "review_comments_sent"
  | "quota_warning"
  | "error"
  | "crash_recovered"
  | "plan_proposed"
  | "plan_confirmed"
  | "conflict_detected"
  | "blob_offloaded";

export interface Project {
  id: string;
  name: string;
  repo_path: string;
  default_branch: string;
  coordinator_instructions: string;
  adapter_override?: string | null;
  created_at: string;
}

export interface Task {
  id: string;
  project_id: string;
  parent_task_id?: string | null;
  squad_role?: "lead" | "engineer" | "reviewer" | null;
  base_ref?: string | null;
  squad_phase?: "scouting" | "plan_pending" | "executing" | "reviewing" | "ready" | "stopped" | null;
  title: string;
  state: TaskState;
  blocked_kind: BlockedKind | null;
  stage: string;
  worktree_path: string;
  branch_name: string;
  adapter_kind: string;
  task_template?: string | null;
  session_id: string | null;
  last_error_summary?: string | null;
  quota_disk_limit_bytes: number;
  quota_timeout_secs: number;
  quota_max_errors: number;
  disk_usage_bytes: number;
  unread_alert: boolean;
  muted: boolean;
  created_at: string;
  updated_at: string;
}

export interface HarnessEvent {
  event_id: string;
  seq: number;
  task_id: string | null;
  project_id: string;
  timestamp: string;
  source: string;
  kind: EventKind;
  payload: Record<string, unknown>;
}

export interface Checkpoint {
  id: string;
  task_id: string;
  label: string;
  git_tree_oid: string;
  session_anchor: string | null;
  changed_files_count: number;
  disk_delta_bytes: number;
  created_at: string;
}

export interface ReviewComment {
  id: string;
  task_id: string;
  file_path: string;
  line_number: number;
  side: string;
  body: string;
  status: string;
  created_at: string;
}

export interface DecisionAction {
  id: string;
  label: string;
  key?: string;
  style?: string;
}

export interface DecisionRequiredPayload {
  card_id: string;
  kind: BlockedKind;
  summary: string;
  context_preview?: string;
  actions: DecisionAction[];
}

interface ChangedFileStat {
  path: string;
  added: number;
  deleted: number;
}

export interface DiffLineItem {
  num: number;
  kind: "ctx" | "add" | "del" | "hunk";
  text: string;
}

export interface DiffFileSnapshot {
  path: string;
  added: number;
  deleted: number;
  lines: DiffLineItem[];
  truncated?: boolean;
  omitted_lines?: number;
  is_binary?: boolean;
}

type MemoryCategory = "schema" | "metric" | "preference" | "temporary";

interface ExperienceSuggestion {
  lesson_id: string;
  trigger_kind: string;
  trigger_label: string;
  what_failed: string;
  what_worked: string;
  suggested_memory: string;
  suggested_category: MemoryCategory;
  suggested_guard_pattern?: string | null;
}

export interface AcceptanceReadyPayload {
  summary: string;
  changed_files: ChangedFileStat[];
  disk_usage_bytes: number;
  test_status: string;
  test_label?: string;
  diff_files?: DiffFileSnapshot[];
  experience_suggestion?: ExperienceSuggestion | null;
  head_oid?: string;
}

export type ExternalOpenTarget = "cursor" | "vscode" | "zed" | "terminal" | "finder";

export interface GlobalSettings {
  model_label: string;
  opencode_bin: string;
  default_disk_limit_mb: number;
  default_timeout_secs: number;
  default_max_errors: number;
  default_adapter: AdapterKind;
  claude_bin: string;
  codex_bin: string;
  cursor_bin: string;
  pi_bin: string;
  share_package_caches: boolean;
  cargo_target_strategy?: "shared" | "isolated";
  macos_sandbox_enabled: boolean;
  custom_vault_patterns?: string[];
  default_workspace_mode?: "worktree" | "direct";
  worktree_setup_command?: string;
  permission_policy?: "guardrail" | "strict" | "bypass";
}

export interface PlanTaskItem {
  id: string;
  title: string;
  prompt: string;
  template?: string | null;
  adapter_kind?: string | null;
  scope_hint: string;
  disk_limit_mb: number;
  timeout_secs: number;
  max_errors: number;
}

export interface PlanPreviewPayload {
  plan_id: string;
  original_prompt: string;
  status: string;
  items: PlanTaskItem[];
  conflict_notes?: string[];
}

export interface BootstrapState {
  mode: "live" | "demo";
  projects: Project[];
  tasks: Task[];
  coordinator_events: HarnessEvent[];
  global_settings: GlobalSettings;
}

export type CoordinatorReply =
  | { kind: "tasks"; tasks: Task[] }
  | { kind: "plan"; plan: PlanPreviewPayload }
  | { kind: "status"; text: string }
  | { kind: "reply"; text: string };

export interface TaskDetail {
  task: Task;
  events: HarnessEvent[];
  checkpoints: Checkpoint[];
  review_comments: ReviewComment[];
}

export interface ToastAlert {
  id: string;
  task_id: string;
  tag: string;
  title: string;
  summary: string;
  kind: BlockedKind;
}

export interface RuntimeStatus {
  opencode_available: boolean;
  opencode_path: string | null;
  claude_available: boolean;
  claude_path: string | null;
  codex_available: boolean;
  codex_path: string | null;
  cursor_available: boolean;
  cursor_path: string | null;
  pi_available: boolean;
  pi_path: string | null;
  gemini_available: boolean;
  gemini_path: string | null;
  repo_valid: boolean;
  repo_root: string | null;
  repo_error: string | null;
  brain_connected?: boolean;
  brain_model?: string | null;
}

export interface SetProjectRepoResult {
  project: Project;
  runtime_status: RuntimeStatus;
}

export interface SetGlobalSettingsResult {
  global_settings: GlobalSettings;
  runtime_status: RuntimeStatus;
}

export interface QuickInitResult {
  project: Project;
  global_settings: GlobalSettings;
  runtime_status: RuntimeStatus;
}

interface SafetyCheckReport {
  managed_by_kerb: boolean;
  clean_working_tree: boolean;
  merged_or_pushed: boolean;
  no_running_processes: boolean;
  not_locked: boolean;
}

export interface MergeSafetyStatus {
  is_real_worktree: boolean;
  is_direct_checkout?: boolean;
  disk_usage_bytes: number;
  report: SafetyCheckReport;
}

export interface HubEnvelope {
  event: HarnessEvent;
  task: Task | null;
  toast: ToastAlert | null;
}

export interface MemoryCreateInput {
  project_id?: string | null;
  category?: MemoryCategory;
  durability?: "permanent" | "temporary";
  content: string;
  tags?: string[];
  source?: string;
  importance?: number;
  source_task_id?: string | null;
  origin_time?: string | null;
  expires_at?: string | null;
}

export interface SteerTaskResult {
  delivered: "live_steer" | "queued";
}

export interface Autopilot {
  id: string;
  project_id: string;
  name: string;
  prompt: string;
  adapter_override?: string | null;
  precheck_command?: string | null;
  last_precheck_status?: string | null;
  interval_minutes: number;
  enabled: boolean;
  last_run_at?: string | null;
  next_run_at: string;
  last_task_id?: string | null;
  created_at: string;
}

export interface AutopilotCreateInput {
  project_id: string;
  name: string;
  prompt: string;
  adapter_override?: string | null;
  precheck_command?: string | null;
  interval_minutes: number;
}

export interface AutopilotRunResult {
  outcome: "precheck_passed" | "task_dispatched";
  task?: unknown | null;
  precheck_output?: string | null;
}

export type HarnessRuleKind =
  | "guard_allow"
  | "guard_deny"
  | "verify_gate"
  | "pitfall"
  | "route_pref";

export interface HarnessRule {
  id: string;
  project_id: string;
  kind: HarnessRuleKind;
  pattern: string;
  value: string;
  enabled: boolean;
  hit_count: number;
  last_hit_at?: string | null;
  source: "manual" | "evolved" | string;
  created_at: string;
}

export interface HarnessRuleCreateInput {
  project_id: string;
  kind: HarnessRuleKind;
  pattern: string;
  value?: string;
  source?: string;
}

export interface HarnessProposal {
  id: string;
  project_id: string;
  kind: HarnessRuleKind;
  pattern: string;
  value: string;
  title: string;
  rationale: string;
  evidence_count: number;
  status: "pending" | "adopted" | "dismissed" | string;
  probe_status: "none" | "passed" | "failed" | string;
  probe_output: string;
  created_at: string;
  resolved_at?: string | null;
}

export interface AgentRouteStat {
  project_id: string;
  scope_tag: string;
  adapter_kind: string;
  merged_count: number;
  first_pass_count: number;
  rework_count: number;
  failed_count: number;
  updated_at: string;
}

export interface HarnessDnaSnapshot {
  project_id: string;
  rules: HarnessRule[];
  proposals: HarnessProposal[];
  route_stats: AgentRouteStat[];
  control_sock_path?: string | null;
  control_sock_active: boolean;
}

export interface ProbeResult {
  passed: boolean;
  exit_code: number;
  output_tail: string;
}

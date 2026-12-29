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

export type EventKind =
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

export interface DecisionResolvedPayload {
  card_id: string;
  kind: BlockedKind;
  action_id: string;
  action_label: string;
}

export interface ToolCallItem {
  tool: string;
  summary: string;
  status: string;
  duration_ms?: number;
}

export interface ToolCallBatchPayload {
  count: number;
  label: string;
  duration_ms: number;
  summary?: string;
  items: ToolCallItem[];
  raw_ref?: string;
  raw_bytes?: number;
  spilled_to_blob?: boolean;
}

export interface CheckpointCreatedPayload {
  checkpoint_id: string;
  sequence_num?: number;
  label: string;
  git_tree_oid: string;
  session_anchor?: string;
  changed_files_count: number;
  disk_delta_bytes: number;
}

export interface ChangedFileStat {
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

export interface ExperienceSuggestion {
  lesson_id: string;
  trigger_kind: string;
  trigger_label: string;
  what_failed: string;
  what_worked: string;
  suggested_memory: string;
  suggested_category: MemoryCategory;
  suggested_guard_pattern?: string | null;
}

export interface LeadReviewNotice {
  verdict: string;
  rework_note?: string | null;
}

export interface AcceptanceReadyPayload {
  summary: string;
  changed_files: ChangedFileStat[];
  disk_usage_bytes: number;
  test_status: string;
  test_label?: string;
  diff_files?: DiffFileSnapshot[];
  experience_suggestion?: ExperienceSuggestion | null;
  lead_review?: LeadReviewNotice | null;
}

export interface ReviewCommentEntry {
  id: string;
  path: string;
  line: number;
  side: string;
  body: string;
}

export interface ReviewCommentsSentPayload {
  comments: ReviewCommentEntry[];
}

export type ExternalOpenTarget = "cursor" | "vscode" | "zed" | "terminal" | "finder";

export interface GlobalSettings {
  model_label: string;
  opencode_bin: string;
  default_disk_limit_mb: number;
  default_timeout_secs: number;
  default_max_errors: number;
  default_adapter: "opencode" | "claude_code" | "codex";
  claude_bin: string;
  codex_bin: string;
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

export interface OrphanWorktreeInfo {
  path: string;
  size_bytes: number;
}

export interface CompactionReport {
  compacted_events: number;
  saved_bytes: number;
  retention_days: number;
}

export interface BootstrapState {
  mode: "live" | "demo";
  projects: Project[];
  tasks: Task[];
  coordinator_events: HarnessEvent[];
  global_settings: GlobalSettings;
}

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

export interface SafetyCheckReport {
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

export type MemoryCategory = "schema" | "metric" | "preference" | "temporary";

export interface MemoryItem {
  id: string;
  project_id: string | null;
  category: MemoryCategory;
  durability: "permanent" | "temporary";
  content: string;
  tags: string[];
  source: string;
  importance: number;
  access_count: number;
  source_task_id: string | null;
  origin_time: string;
  expires_at: string | null;
  created_at: string;
  updated_at: string;
}

export interface MemoryArchiveItem {
  id: string;
  original_id: string;
  project_id: string | null;
  category: MemoryCategory;
  durability: "permanent" | "temporary";
  content: string;
  tags: string[];
  source: string;
  importance: number;
  access_count: number;
  source_task_id: string | null;
  origin_time: string;
  original_created_at: string;
  original_updated_at: string;
  archived_at: string;
  archived_reason: string;
  merged_into: string | null;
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

export interface MemoryUpdateInput {
  content: string;
  category?: MemoryCategory;
  durability?: "permanent" | "temporary";
  tags?: string[];
  importance?: number;
}

export interface MemorySleepReport {
  archived_expired: number;
  archived_duplicates: number;
  purged_archive: number;
  remaining_active: number;
}

export function formatMB(bytes: number): string {
  return `${Math.round(bytes / (1024 * 1024))} MB`;
}

export function formatGB(bytes: number): string {
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatHHMM(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso.slice(11, 16);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

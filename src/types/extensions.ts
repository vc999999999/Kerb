export type AdapterKind = "opencode" | "claude_code" | "codex" | "cursor" | "pi";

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

export interface ExtendedRuntimeStatus {
  opencode_available: boolean;
  opencode_path: string | null;
  claude_available: boolean;
  claude_path: string | null;
  codex_available: boolean;
  codex_path: string | null;
  cursor_available?: boolean;
  cursor_path?: string | null;
  pi_available?: boolean;
  pi_path?: string | null;
  gemini_available?: boolean;
  gemini_path?: string | null;
  repo_valid: boolean;
  repo_root: string | null;
  repo_error: string | null;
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

export interface ExtendedPlanTaskItem {
  id: string;
  title: string;
  prompt: string;
  template?: string | null;
  adapter_kind?: string | null;
  scope_hint?: string;
  disk_limit_mb: number;
  timeout_secs: number;
  max_errors: number;
}

export type SquadCoordinatorReply =
  | { kind: "tasks"; tasks: unknown[] }
  | { kind: "plan"; plan: unknown }
  | { kind: "status" | "reply"; text: string };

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

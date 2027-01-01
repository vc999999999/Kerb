import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  Autopilot,
  AutopilotCreateInput,
  AutopilotRunResult,
  BlockedKind,
  BootstrapState,
  DiffFileSnapshot,
  ExternalOpenTarget,
  GlobalSettings,
  HubEnvelope,
  MemoryCreateInput,
  MergeSafetyStatus,
  PlanTaskItem,
  Project,
  QuickInitResult,
  ReviewComment,
  RuntimeStatus,
  SetGlobalSettingsResult,
  SetProjectRepoResult,
  SteerTaskResult,
  Task,
  TaskDetail,
} from "../types/protocol";

const HARNESS_EVENT_CHANNEL = "kerb://harness-event";

export const kerbApi = {
  getBootstrapState: () => invoke<BootstrapState>("get_bootstrap_state"),
  getRuntimeStatus: (projectId?: string) =>
    invoke<RuntimeStatus>("get_runtime_status", { projectId: projectId ?? null }),
  getAllRuntimeStatuses: () => invoke<Record<string, RuntimeStatus>>("get_all_runtime_statuses"),
  getGlobalSettings: () => invoke<GlobalSettings>("get_global_settings"),
  updateGlobalSettings: (settings: GlobalSettings) =>
    invoke<SetGlobalSettingsResult>("update_global_settings", { settings }),
  updateCoordinatorInstructions: (projectId: string, instructions: string) =>
    invoke<Project>("update_coordinator_instructions", { projectId, instructions }),
  updateProjectAdapter: (projectId: string, adapterOverride: string | null) =>
    invoke<Project>("update_project_adapter", { projectId, adapterOverride }),
  pickDirectory: () => invoke<string | null>("pick_directory"),
  cleanOrphanWorktrees: () => invoke<[number, number]>("clean_orphan_worktrees"),
  getTaskLiveDiff: (taskId: string) => invoke<DiffFileSnapshot[]>("get_task_live_diff", { taskId }),
  confirmDispatchPlan: (projectId: string, items: PlanTaskItem[], planId?: string) =>
    invoke<Task[]>("confirm_dispatch_plan", { projectId, items, planId: planId ?? null }),
  cancelDispatchPlan: (projectId: string, planId: string) =>
    invoke<void>("cancel_dispatch_plan", { projectId, planId }),
  setProjectRepo: (projectId: string, repoPath: string) =>
    invoke<SetProjectRepoResult>("set_project_repo", { projectId, repoPath }),
  addProject: (repoPath: string, coordinatorInstructions?: string) =>
    invoke<SetProjectRepoResult>("add_project", {
      repoPath,
      coordinatorInstructions: coordinatorInstructions ?? null,
    }),
  quickInitWorkspace: () => invoke<QuickInitResult>("quick_init_workspace"),
  removeProject: (projectId: string) => invoke<void>("remove_project", { projectId }),
  cancelTask: (taskId: string) => invoke<HubEnvelope>("cancel_task", { taskId }),
  steerTask: (taskId: string, body: string) =>
    invoke<SteerTaskResult>("steer_task", { taskId, body }),
  steerTaskSampling: (taskId: string, samplingToken: string) =>
    invoke<HubEnvelope>("steer_task_sampling", { taskId, samplingToken }),
  retryTask: (taskId: string) => invoke<HubEnvelope>("retry_task", { taskId }),
  // Never forces its way past uncommitted work unless the caller explicitly opts in.
  deleteTask: (taskId: string, force = false) =>
    invoke<HubEnvelope>("delete_task", { taskId, force }),
  diffCheckpoint: (taskId: string, checkpointId: string) =>
    invoke<DiffFileSnapshot[]>("diff_checkpoint", { taskId, checkpointId }),
  restoreCheckpoint: (taskId: string, checkpointId: string) =>
    invoke<HubEnvelope>("restore_checkpoint", { taskId, checkpointId }),
  getMergeSafety: (taskId: string) => invoke<MergeSafetyStatus>("get_merge_safety", { taskId }),
  getTaskDetail: (taskId: string) => invoke<TaskDetail>("get_task_detail", { taskId }),
  ackTaskAlert: (taskId: string) => invoke<Task>("ack_task_alert", { taskId }),
  sendTaskMessage: (taskId: string, body: string) =>
    invoke<HubEnvelope>("send_task_message", { taskId, body }),
  resolveDecision: (
    taskId: string,
    cardId: string,
    kind: BlockedKind,
    actionId: string,
    actionLabel: string,
  ) =>
    invoke<HubEnvelope>("resolve_decision", {
      taskId,
      cardId,
      kind,
      actionId,
      actionLabel,
    }),
  saveReviewComment: (
    taskId: string,
    filePath: string,
    lineNumber: number,
    side: string,
    body: string,
  ) =>
    invoke<ReviewComment>("save_review_comment", {
      taskId,
      filePath,
      lineNumber,
      side,
      body,
    }),
  deleteReviewComment: (commentId: string) =>
    invoke<void>("delete_review_comment", { commentId }),
  submitReviewComments: (taskId: string) =>
    invoke<HubEnvelope>("submit_review_comments", { taskId }),
  mergeTask: (taskId: string, force = false) =>
    invoke<HubEnvelope[]>("merge_task", { taskId, force }),
  openTaskWorkspace: (taskId: string, target: ExternalOpenTarget) =>
    invoke<void>("open_task_workspace", { taskId, target }),
  simulateEvent: (kind: string, taskId?: string) =>
    invoke<HubEnvelope>("simulate_event", { kind, taskId: taskId ?? null }),
  createMemory: (input: MemoryCreateInput) => invoke("create_memory", { input }),
  listAutopilots: () => invoke<Autopilot[]>("list_autopilots"),
  createAutopilot: (input: AutopilotCreateInput) => invoke<Autopilot>("create_autopilot", { input }),
  toggleAutopilot: (id: string, enabled: boolean) =>
    invoke<Autopilot>("toggle_autopilot", { id, enabled }),
  deleteAutopilot: (id: string) => invoke<void>("delete_autopilot", { id }),
  runAutopilotNow: (id: string) => invoke<AutopilotRunResult>("run_autopilot_now", { id }),
  onHarnessEvent: (handler: (env: HubEnvelope) => void): Promise<UnlistenFn> =>
    listen<HubEnvelope>(HARNESS_EVENT_CHANNEL, (event) => handler(event.payload)),
};

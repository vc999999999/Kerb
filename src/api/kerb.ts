import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  BlockedKind,
  BootstrapState,
  CompactionReport,
  DiffFileSnapshot,
  ExternalOpenTarget,
  GlobalSettings,
  HubEnvelope,
  MemoryArchiveItem,
  MemoryCreateInput,
  MemoryItem,
  MemorySleepReport,
  MemoryUpdateInput,
  MergeSafetyStatus,
  OrphanWorktreeInfo,
  PlanTaskItem,
  PlanPreviewPayload,
  Project,
  QuickInitResult,
  ReviewComment,
  RuntimeStatus,
  SetGlobalSettingsResult,
  SetProjectRepoResult,
  Task,
  TaskDetail,
} from "../types/protocol";

export const HARNESS_EVENT_CHANNEL = "kerb://harness-event";
export const FOCUS_TASK_CHANNEL = "kerb://focus-task";

type CoordinatorReply =
  | { kind: "tasks"; tasks: Task[] }
  | { kind: "plan"; plan: PlanPreviewPayload }
  | { kind: "status"; text: string }
  | { kind: "reply"; text: string };

export const kerbApi = {
  getBootstrapState(): Promise<BootstrapState> {
    return invoke<BootstrapState>("get_bootstrap_state");
  },
  getRuntimeStatus(projectId?: string): Promise<RuntimeStatus> {
    return invoke<RuntimeStatus>("get_runtime_status", {
      projectId: projectId ?? null,
    });
  },
  getAllRuntimeStatuses(): Promise<Record<string, RuntimeStatus>> {
    return invoke<Record<string, RuntimeStatus>>("get_all_runtime_statuses");
  },
  getGlobalSettings(): Promise<GlobalSettings> {
    return invoke<GlobalSettings>("get_global_settings");
  },
  updateGlobalSettings(settings: GlobalSettings): Promise<SetGlobalSettingsResult> {
    return invoke<SetGlobalSettingsResult>("update_global_settings", { settings });
  },
  updateCoordinatorInstructions(
    projectId: string,
    instructions: string,
  ): Promise<Project> {
    return invoke<Project>("update_coordinator_instructions", {
      projectId,
      instructions,
    });
  },
  updateProjectAdapter(
    projectId: string,
    adapterOverride: string | null,
  ): Promise<Project> {
    return invoke<Project>("update_project_adapter", {
      projectId,
      adapterOverride,
    });
  },
  pickDirectory(): Promise<string | null> {
    return invoke<string | null>("pick_directory");
  },
  scanOrphanWorktrees(): Promise<OrphanWorktreeInfo[]> {
    return invoke<OrphanWorktreeInfo[]>("scan_orphan_worktrees");
  },
  cleanOrphanWorktrees(): Promise<[number, number]> {
    return invoke<[number, number]>("clean_orphan_worktrees");
  },
  getTaskLiveDiff(taskId: string): Promise<DiffFileSnapshot[]> {
    return invoke<DiffFileSnapshot[]>("get_task_live_diff", { taskId });
  },
  confirmDispatchPlan(
    projectId: string,
    items: PlanTaskItem[],
    planId?: string,
  ): Promise<Task[]> {
    return invoke<Task[]>("confirm_dispatch_plan", {
      projectId,
      items,
      planId: planId ?? null,
    });
  },
  cancelDispatchPlan(projectId: string, planId: string): Promise<void> {
    return invoke<void>("cancel_dispatch_plan", { projectId, planId });
  },
  compactColdEvents(retentionDays = 30): Promise<CompactionReport> {
    return invoke<CompactionReport>("compact_cold_events", { retentionDays });
  },
  readEventBlob(rawRef: string): Promise<string> {
    return invoke<string>("read_event_blob", { rawRef });
  },
  sendCoordinatorMessage(projectId: string, message: string): Promise<CoordinatorReply> {
    return invoke<CoordinatorReply>("send_coordinator_message", { projectId, message });
  },
  setProjectRepo(projectId: string, repoPath: string): Promise<SetProjectRepoResult> {
    return invoke<SetProjectRepoResult>("set_project_repo", { projectId, repoPath });
  },
  addProject(
    repoPath: string,
    coordinatorInstructions?: string,
  ): Promise<SetProjectRepoResult> {
    return invoke<SetProjectRepoResult>("add_project", {
      repoPath,
      coordinatorInstructions: coordinatorInstructions ?? null,
    });
  },
  quickInitWorkspace(): Promise<QuickInitResult> {
    return invoke<QuickInitResult>("quick_init_workspace");
  },
  removeProject(projectId: string): Promise<void> {
    return invoke<void>("remove_project", { projectId });
  },
  cancelTask(taskId: string): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("cancel_task", { taskId });
  },
  steerTaskSampling(taskId: string, samplingToken: string): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("steer_task_sampling", { taskId, samplingToken });
  },
  retryTask(taskId: string): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("retry_task", { taskId });
  },
  archiveTask(taskId: string, force = false): Promise<HubEnvelope[]> {
    return invoke<HubEnvelope[]>("archive_task", { taskId, force });
  },
  deleteTask(taskId: string, force = true): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("delete_task", { taskId, force });
  },
  diffCheckpoint(taskId: string, checkpointId: string): Promise<DiffFileSnapshot[]> {
    return invoke<DiffFileSnapshot[]>("diff_checkpoint", { taskId, checkpointId });
  },
  restoreCheckpoint(taskId: string, checkpointId: string): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("restore_checkpoint", { taskId, checkpointId });
  },
  getMergeSafety(taskId: string): Promise<MergeSafetyStatus> {
    return invoke<MergeSafetyStatus>("get_merge_safety", { taskId });
  },
  getTaskDetail(taskId: string): Promise<TaskDetail> {
    return invoke<TaskDetail>("get_task_detail", { taskId });
  },
  ackTaskAlert(taskId: string): Promise<Task> {
    return invoke<Task>("ack_task_alert", { taskId });
  },
  toggleTaskMute(taskId: string): Promise<Task> {
    return invoke<Task>("toggle_task_mute", { taskId });
  },
  createTask(projectId: string, title: string, prompt: string): Promise<Task> {
    return invoke<Task>("create_task", { projectId, title, prompt });
  },
  sendTaskMessage(taskId: string, body: string): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("send_task_message", { taskId, body });
  },
  resolveDecision(
    taskId: string,
    cardId: string,
    kind: BlockedKind,
    actionId: string,
    actionLabel: string,
  ): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("resolve_decision", {
      taskId,
      cardId,
      kind,
      actionId,
      actionLabel,
    });
  },
  saveReviewComment(
    taskId: string,
    filePath: string,
    lineNumber: number,
    side: string,
    body: string,
  ): Promise<ReviewComment> {
    return invoke<ReviewComment>("save_review_comment", {
      taskId,
      filePath,
      lineNumber,
      side,
      body,
    });
  },
  deleteReviewComment(commentId: string): Promise<void> {
    return invoke<void>("delete_review_comment", { commentId });
  },
  submitReviewComments(taskId: string): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("submit_review_comments", { taskId });
  },
  mergeTask(taskId: string): Promise<HubEnvelope[]> {
    return invoke<HubEnvelope[]>("merge_task", { taskId });
  },
  openTaskWorkspace(taskId: string, target: ExternalOpenTarget): Promise<void> {
    return invoke<void>("open_task_workspace", { taskId, target });
  },
  simulateEvent(kind: string, taskId?: string): Promise<HubEnvelope> {
    return invoke<HubEnvelope>("simulate_event", {
      kind,
      taskId: taskId ?? null,
    });
  },
  listMemories(
    projectId?: string | null,
    category?: string | null,
    query?: string | null,
    offset = 0,
  ): Promise<MemoryItem[]> {
    return invoke<MemoryItem[]>("list_memories", {
      projectId: projectId ?? null,
      category: category ?? null,
      query: query ?? null,
      offset,
    });
  },
  createMemory(input: MemoryCreateInput): Promise<MemoryItem> {
    return invoke<MemoryItem>("create_memory", { input });
  },
  updateMemory(id: string, input: MemoryUpdateInput): Promise<MemoryItem> {
    return invoke<MemoryItem>("update_memory", { id, input });
  },
  archiveMemory(id: string): Promise<void> {
    return invoke<void>("archive_memory", { id });
  },
  listMemoryArchive(projectId: string | null, offset = 0): Promise<MemoryArchiveItem[]> {
    return invoke<MemoryArchiveItem[]>("list_memory_archive", { projectId, offset });
  },
  restoreMemory(archiveId: string): Promise<MemoryItem> {
    return invoke<MemoryItem>("restore_memory", { archiveId });
  },
  runMemorySleep(): Promise<MemorySleepReport> {
    return invoke<MemorySleepReport>("run_memory_sleep");
  },
  addProjectSqlGuard(projectId: string, tableName: string): Promise<void> {
    return invoke("add_project_sql_guard", { projectId, tableName });
  },
  onHarnessEvent(handler: (env: HubEnvelope) => void): Promise<UnlistenFn> {
    return listen<HubEnvelope>(HARNESS_EVENT_CHANNEL, (event) => {
      handler(event.payload);
    });
  },
  onFocusTask(handler: (taskId: string) => void): Promise<UnlistenFn> {
    return listen<string>(FOCUS_TASK_CHANNEL, (event) => {
      handler(event.payload);
    });
  },
};

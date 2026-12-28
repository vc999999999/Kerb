import { createStore, produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import type {
  BlockedKind,
  DiffFileSnapshot,
  GlobalSettings,
  HarnessEvent,
  HubEnvelope,
  Project,
  RuntimeStatus,
  Task,
  TaskDetail,
  ToastAlert,
} from "../types/protocol";

export interface ToastItem extends ToastAlert {
  paused: boolean;
}

export interface AppStoreState {
  loading: boolean;
  error: string | null;
  theme: "carbon" | "paper";
  projects: Project[];
  activeProjectId: string; // "all" or project.id
  dispatchProjectId: string | null;
  globalSettings: GlobalSettings | null;
  runtimeStatuses: Record<string, RuntimeStatus>;
  tasks: Task[];
  coordinatorEvents: HarnessEvent[];
  taskDetails: Record<string, TaskDetail>;
  activeId: string; // task.id or "coordinator"
  runningCollapsed: boolean;
  archiveCollapsed: boolean;
  paletteOpen: boolean;
  repoModalOpen: boolean;
  settingsModalOpen: boolean;
  drawerTaskId: string | null;
  drawerFileIdx: number;
  drawerLiveFiles: DiffFileSnapshot[] | null;
  drawerCheckpoint: { id: string; label: string; files: DiffFileSnapshot[] } | null;
  draftCommentLine: number | null;
  mergeModalTaskId: string | null;
  composerPrefill: string | null;
  toasts: ToastItem[];
}

const THEME_STORAGE_KEY = "kerb-theme";

function loadInitialTheme(): "carbon" | "paper" {
  try {
    const saved = localStorage.getItem(THEME_STORAGE_KEY);
    return saved === "paper" ? "paper" : "carbon";
  } catch {
    return "carbon";
  }
}

export const [appStore, setAppStore] = createStore<AppStoreState>({
  loading: true,
  error: null,
  theme: loadInitialTheme(),
  projects: [],
  activeProjectId: "all",
  dispatchProjectId: null,
  globalSettings: null,
  runtimeStatuses: {},
  tasks: [],
  coordinatorEvents: [],
  taskDetails: {},
  activeId: "coordinator",
  runningCollapsed: false,
  archiveCollapsed: true,
  paletteOpen: false,
  repoModalOpen: false,
  settingsModalOpen: false,
  drawerTaskId: null,
  drawerFileIdx: 0,
  drawerLiveFiles: null,
  drawerCheckpoint: null,
  draftCommentLine: null,
  mergeModalTaskId: null,
  composerPrefill: null,
  toasts: [],
});

const toastTimers = new Map<string, number>();

export function projectById(projectId: string | null | undefined): Project | undefined {
  if (!projectId) return undefined;
  return appStore.projects.find((p) => p.id === projectId);
}

export function projectName(projectId: string | null | undefined): string {
  return projectById(projectId)?.name ?? "project";
}

export function activeProject(): Project | null {
  if (appStore.activeProjectId === "all") return null;
  return projectById(appStore.activeProjectId) ?? null;
}

export function effectiveDispatchProject(): Project | null {
  const focused = activeProject();
  if (focused) return focused;
  const preferred = projectById(appStore.dispatchProjectId);
  if (preferred) return preferred;
  return appStore.projects[0] ?? null;
}

export function effectiveProjectAdapter(
  projectId: string,
): "opencode" | "claude_code" | "codex" {
  const proj = projectById(projectId);
  const raw = (
    proj?.adapter_override?.trim() ||
    appStore.globalSettings?.default_adapter ||
    "opencode"
  ).toLowerCase();
  if (raw === "claude_code" || raw === "claude") return "claude_code";
  if (raw === "codex") return "codex";
  return "opencode";
}

export function isProjectLive(projectId: string): boolean {
  const st = appStore.runtimeStatuses[projectId];
  if (!st?.repo_valid) return false;
  const adapter = effectiveProjectAdapter(projectId);
  if (adapter === "claude_code") return Boolean(st.claude_available);
  if (adapter === "codex") return Boolean(st.codex_available);
  return Boolean(st.opencode_available);
}

export function projectAttentionCount(projectId: string): number {
  return appStore.tasks.filter(
    (t) =>
      t.project_id === projectId &&
      (t.state === "blocked" || t.state === "failed"),
  ).length;
}

export function totalAttentionCount(): number {
  return appStore.tasks.filter(
    (t) => t.state === "blocked" || t.state === "failed",
  ).length;
}

export function scopedTasks(): Task[] {
  if (appStore.activeProjectId === "all") {
    return appStore.tasks;
  }
  return appStore.tasks.filter((t) => t.project_id === appStore.activeProjectId);
}

export function visibleTasks(): Task[] {
  return scopedTasks().filter(
    (t) => t.state !== "merged" && t.state !== "archived",
  );
}

export function scopedCoordinatorEvents(): HarnessEvent[] {
  if (appStore.activeProjectId === "all") {
    return appStore.coordinatorEvents;
  }
  return appStore.coordinatorEvents.filter(
    (e) => e.project_id === appStore.activeProjectId,
  );
}

export function setActiveProject(projectId: string): void {
  setAppStore("activeProjectId", projectId);
  if (projectId !== "all") {
    setAppStore("dispatchProjectId", projectId);
  }
  if (appStore.activeId !== "coordinator") {
    const cur = appStore.tasks.find((t) => t.id === appStore.activeId);
    if (cur && projectId !== "all" && cur.project_id !== projectId) {
      const nextList = appStore.tasks.filter(
        (t) =>
          t.project_id === projectId &&
          t.state !== "merged" &&
          t.state !== "archived",
      );
      const nextAttention = nextList.find(
        (t) => t.state === "blocked" || t.state === "failed",
      );
      const next = nextAttention ?? nextList[0];
      if (next) {
        void selectTask(next.id, false);
      } else {
        setAppStore("activeId", "coordinator");
      }
    }
  }
}

export function applyTheme(theme: "carbon" | "paper"): void {
  document.documentElement.dataset.theme = theme;
  setAppStore("theme", theme);
  try {
    localStorage.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // ignore storage failures
  }
}

export function toggleTheme(): void {
  applyTheme(appStore.theme === "carbon" ? "paper" : "carbon");
}

function scheduleToastRemoval(toastId: string): void {
  const existing = toastTimers.get(toastId);
  if (existing !== undefined) {
    window.clearTimeout(existing);
  }
  const timer = window.setTimeout(() => {
    const found = appStore.toasts.find((t) => t.id === toastId);
    if (!found) {
      toastTimers.delete(toastId);
      return;
    }
    if (found.paused) {
      scheduleToastRemoval(toastId);
      return;
    }
    dismissToast(toastId);
  }, 6000);
  toastTimers.set(toastId, timer);
}

export function pushToast(alert: ToastAlert): void {
  setAppStore(
    produce((draft) => {
      draft.toasts.push({ ...alert, paused: false });
      while (draft.toasts.length > 2) {
        const evicted = draft.toasts.shift();
        if (evicted) {
          const timer = toastTimers.get(evicted.id);
          if (timer !== undefined) {
            window.clearTimeout(timer);
            toastTimers.delete(evicted.id);
          }
        }
      }
    }),
  );
  scheduleToastRemoval(alert.id);
}

export function setToastPaused(toastId: string, paused: boolean): void {
  setAppStore("toasts", (t) => t.id === toastId, "paused", paused);
}

export function dismissToast(toastId: string): void {
  const timer = toastTimers.get(toastId);
  if (timer !== undefined) {
    window.clearTimeout(timer);
    toastTimers.delete(toastId);
  }
  setAppStore("toasts", (list) => list.filter((t) => t.id !== toastId));
}

function upsertTask(task: Task): void {
  setAppStore(
    produce((draft) => {
      const idx = draft.tasks.findIndex((t) => t.id === task.id);
      if (idx === -1) {
        draft.tasks.unshift(task);
      } else {
        draft.tasks[idx] = task;
      }
      if (draft.taskDetails[task.id]) {
        draft.taskDetails[task.id].task = task;
      }
    }),
  );
}

export function applyEnvelope(env: HubEnvelope): void {
  if (env.task) {
    upsertTask(env.task);
  }

  const tid = env.event.task_id;
  if (tid === null) {
    setAppStore(
      produce((draft) => {
        if (!draft.coordinatorEvents.some((e) => e.event_id === env.event.event_id)) {
          draft.coordinatorEvents.push(env.event);
        }
      }),
    );
  } else {
    setAppStore(
      produce((draft) => {
        const detail = draft.taskDetails[tid];
        if (!detail) return;
        if (!detail.events.some((e) => e.event_id === env.event.event_id)) {
          detail.events.push(env.event);
        }
        if (env.event.kind === "checkpoint_created") {
          const p = env.event.payload;
          const cpId =
            typeof p.checkpoint_id === "string"
              ? p.checkpoint_id
              : env.event.event_id;
          if (!detail.checkpoints.some((c) => c.id === cpId)) {
            detail.checkpoints.push({
              id: cpId,
              task_id: tid,
              label: String(p.label ?? "Checkpoint"),
              git_tree_oid: String(p.git_tree_oid ?? "tree:000000"),
              session_anchor:
                typeof p.session_anchor === "string" ? p.session_anchor : null,
              changed_files_count: Number(p.changed_files_count ?? 0),
              disk_delta_bytes: Number(p.disk_delta_bytes ?? 0),
              created_at: env.event.timestamp,
            });
          }
        }
        if (env.event.kind === "review_comments_sent") {
          for (const c of detail.review_comments) {
            if (c.status === "draft") c.status = "sent";
          }
        }
      }),
    );
  }

  if (env.toast) {
    pushToast(env.toast);
  }
}

export async function refreshAllRuntimeStatuses(): Promise<void> {
  try {
    const map = await kerbApi.getAllRuntimeStatuses();
    setAppStore("runtimeStatuses", map);
  } catch {
    // ignore runtime probe failures
  }
}

export async function bootstrapApp(): Promise<void> {
  applyTheme(appStore.theme);
  try {
    const boot = await kerbApi.getBootstrapState();
    setAppStore(
      produce((draft) => {
        draft.projects = boot.projects;
        draft.activeProjectId = "all";
        draft.dispatchProjectId = boot.projects[0]?.id ?? null;
        draft.globalSettings = boot.global_settings;
        draft.tasks = boot.tasks;
        draft.coordinatorEvents = boot.coordinator_events;
        draft.loading = false;
      }),
    );

    await refreshAllRuntimeStatuses();

    const firstAttention = boot.tasks.find(
      (t) => t.state === "blocked" || t.state === "failed",
    );
    const firstVisible =
      firstAttention ??
      boot.tasks.find((t) => t.state !== "merged" && t.state !== "archived");

    if (firstVisible) {
      await selectTask(firstVisible.id, false);
    } else {
      setAppStore("activeId", "coordinator");
    }
  } catch (err) {
    setAppStore({
      loading: false,
      error: err instanceof Error ? err.message : String(err),
    });
  }
}

export async function ensureTaskDetail(taskId: string): Promise<TaskDetail | null> {
  const cached = appStore.taskDetails[taskId];
  if (cached) return cached;
  try {
    const detail = await kerbApi.getTaskDetail(taskId);
    setAppStore("taskDetails", taskId, detail);
    return detail;
  } catch {
    return null;
  }
}

export async function selectTask(taskId: string, autoAck = true): Promise<void> {
  const existing = appStore.tasks.find((t) => t.id === taskId);
  if (
    existing &&
    appStore.activeProjectId !== "all" &&
    appStore.activeProjectId !== existing.project_id
  ) {
    setAppStore("activeProjectId", "all");
  }
  setAppStore("activeId", taskId);
  await ensureTaskDetail(taskId);
  requestAnimationFrame(() => {
    const streamEl = document.querySelector(".stream");
    if (streamEl) {
      streamEl.scrollTop = streamEl.scrollHeight;
    }
  });
  const task = appStore.tasks.find((t) => t.id === taskId);
  if (autoAck && task?.unread_alert && document.hasFocus()) {
    const updated = await kerbApi.ackTaskAlert(taskId);
    upsertTask(updated);
  }
}

export function selectCoordinator(): void {
  setAppStore("activeId", "coordinator");
}

export function prefillCoordinatorComposer(prefix: string): void {
  setAppStore({
    activeId: "coordinator",
    composerPrefill: prefix,
  });
}

export async function toggleMute(taskId: string): Promise<void> {
  const updated = await kerbApi.toggleTaskMute(taskId);
  upsertTask(updated);
}

export async function dispatchNewTask(
  prompt: string,
  explicitProjectId?: string,
): Promise<void> {
  let targetProjectId = explicitProjectId ?? effectiveDispatchProject()?.id;
  let cleanPrompt = prompt.trim();

  // Support "@projectName <prompt>" quick routing when dispatching from ALL view
  if (!explicitProjectId && cleanPrompt.startsWith("@")) {
    const match = cleanPrompt.match(/^@([^\s]+)\s+([\s\S]+)$/);
    if (match) {
      const mention = match[1].toLowerCase();
      const found = appStore.projects.find(
        (p) => p.name.toLowerCase() === mention,
      );
      if (found) {
        targetProjectId = found.id;
        cleanPrompt = match[2].trim();
        setAppStore("dispatchProjectId", found.id);
      }
    }
  }

  if (!targetProjectId || !cleanPrompt) return;
  const created = await kerbApi.sendCoordinatorMessage(targetProjectId, cleanPrompt);
  for (const task of created) {
    upsertTask(task);
    await ensureTaskDetail(task.id);
  }
}

export async function ackActiveIfFocused(): Promise<void> {
  if (!document.hasFocus() || appStore.activeId === "coordinator") return;
  const task = appStore.tasks.find((t) => t.id === appStore.activeId);
  if (task?.unread_alert) {
    const updated = await kerbApi.ackTaskAlert(task.id);
    upsertTask(updated);
  }
}

export async function saveProjectAndGlobalSettings(
  projectId: string,
  instructions: string,
  settings: GlobalSettings,
): Promise<void> {
  const updatedProj = await kerbApi.updateCoordinatorInstructions(
    projectId,
    instructions,
  );
  const res = await kerbApi.updateGlobalSettings(settings);
  setAppStore(
    produce((draft) => {
      const idx = draft.projects.findIndex((p) => p.id === updatedProj.id);
      if (idx !== -1) draft.projects[idx] = updatedProj;
      draft.globalSettings = res.global_settings;
      draft.settingsModalOpen = false;
    }),
  );
  await refreshAllRuntimeStatuses();
}

export async function retryFailedTask(taskId: string): Promise<void> {
  const env = await kerbApi.retryTask(taskId);
  applyEnvelope(env);
}

export async function archiveCurrentTask(taskId: string): Promise<void> {
  const envs = await kerbApi.archiveTask(taskId, true);
  for (const env of envs) applyEnvelope(env);
  if (appStore.activeId === taskId) {
    selectCoordinator();
  }
}

export async function sendMessageToTask(taskId: string, body: string): Promise<void> {
  const env = await kerbApi.sendTaskMessage(taskId, body);
  applyEnvelope(env);
}

export async function resolveDecision(
  taskId: string,
  cardId: string,
  kind: BlockedKind,
  actionId: string,
  actionLabel: string,
): Promise<void> {
  const env = await kerbApi.resolveDecision(taskId, cardId, kind, actionId, actionLabel);
  applyEnvelope(env);
}

export function getTaskDiffFiles(taskId: string): DiffFileSnapshot[] {
  const detail = appStore.taskDetails[taskId];
  if (!detail) return [];
  for (let i = detail.events.length - 1; i >= 0; i--) {
    const ev = detail.events[i];
    if (ev.kind === "acceptance_ready") {
      const files = ev.payload.diff_files as DiffFileSnapshot[] | undefined;
      if (Array.isArray(files) && files.length > 0) return files;
    }
  }
  return [];
}

export async function openDiffDrawer(taskId: string, fileIdx = 0): Promise<void> {
  await ensureTaskDetail(taskId);
  const existing = getTaskDiffFiles(taskId);
  setAppStore({
    drawerTaskId: taskId,
    drawerFileIdx: fileIdx,
    drawerLiveFiles: null,
    drawerCheckpoint: null,
    draftCommentLine: null,
  });
  if (existing.length === 0) {
    try {
      const live = await kerbApi.getTaskLiveDiff(taskId);
      setAppStore("drawerLiveFiles", live);
    } catch {
      // Demo task without real worktree
    }
  }
}

export async function refreshLiveDiff(taskId: string): Promise<void> {
  const live = await kerbApi.getTaskLiveDiff(taskId);
  setAppStore({
    drawerLiveFiles: live,
    drawerFileIdx: 0,
    drawerCheckpoint: null,
  });
}

export async function confirmPlanItems(
  projectId: string,
  items: import("../types/protocol").PlanTaskItem[],
  planId?: string,
): Promise<void> {
  const created = await kerbApi.confirmDispatchPlan(projectId, items, planId);
  for (const t of created) {
    upsertTask(t);
    await ensureTaskDetail(t.id);
  }
}

export async function cancelPlan(
  projectId: string,
  planId: string,
): Promise<void> {
  await kerbApi.cancelDispatchPlan(projectId, planId);
}

export async function saveProjectAdapterOverride(
  projectId: string,
  adapterOverride: string | null,
): Promise<void> {
  const updated = await kerbApi.updateProjectAdapter(projectId, adapterOverride);
  setAppStore(
    produce((draft) => {
      const idx = draft.projects.findIndex((p) => p.id === updated.id);
      if (idx !== -1) draft.projects[idx] = updated;
    }),
  );
}

export async function openCheckpointDiff(
  taskId: string,
  checkpointId: string,
  label: string,
): Promise<void> {
  const files = await kerbApi.diffCheckpoint(taskId, checkpointId);
  setAppStore({
    drawerTaskId: taskId,
    drawerFileIdx: 0,
    drawerCheckpoint: { id: checkpointId, label, files },
    draftCommentLine: null,
  });
}

export async function rollbackToCheckpoint(
  taskId: string,
  checkpointId: string,
): Promise<void> {
  const env = await kerbApi.restoreCheckpoint(taskId, checkpointId);
  applyEnvelope(env);
}

export function closeDiffDrawer(): void {
  setAppStore({
    drawerTaskId: null,
    drawerLiveFiles: null,
    drawerCheckpoint: null,
    draftCommentLine: null,
  });
}

export async function addReviewComment(
  taskId: string,
  filePath: string,
  lineNumber: number,
  body: string,
): Promise<void> {
  const saved = await kerbApi.saveReviewComment(taskId, filePath, lineNumber, "new", body);
  setAppStore(
    produce((draft) => {
      const detail = draft.taskDetails[taskId];
      if (detail) {
        detail.review_comments.push(saved);
      }
      draft.draftCommentLine = null;
    }),
  );
}

export async function removeReviewComment(taskId: string, commentId: string): Promise<void> {
  await kerbApi.deleteReviewComment(commentId);
  setAppStore(
    produce((draft) => {
      const detail = draft.taskDetails[taskId];
      if (detail) {
        detail.review_comments = detail.review_comments.filter((c) => c.id !== commentId);
      }
    }),
  );
}

export async function submitAllReviewComments(taskId: string): Promise<void> {
  const env = await kerbApi.submitReviewComments(taskId);
  applyEnvelope(env);
  closeDiffDrawer();
}

export function openMergeModal(taskId: string): void {
  setAppStore("mergeModalTaskId", taskId);
}

export function closeMergeModal(): void {
  setAppStore("mergeModalTaskId", null);
}

export async function confirmMergeTask(taskId: string): Promise<void> {
  const envs = await kerbApi.mergeTask(taskId);
  for (const env of envs) applyEnvelope(env);
  closeMergeModal();
  selectCoordinator();
}

export async function addNewProject(repoPath: string): Promise<Project> {
  const res = await kerbApi.addProject(repoPath);
  setAppStore(
    produce((draft) => {
      draft.projects.push(res.project);
      draft.runtimeStatuses[res.project.id] = res.runtime_status;
      draft.dispatchProjectId = res.project.id;
    }),
  );
  return res.project;
}

export async function bindProjectRepo(
  projectId: string,
  repoPath: string,
): Promise<void> {
  const res = await kerbApi.setProjectRepo(projectId, repoPath);
  setAppStore(
    produce((draft) => {
      const idx = draft.projects.findIndex((p) => p.id === res.project.id);
      if (idx !== -1) {
        draft.projects[idx] = res.project;
      }
      draft.runtimeStatuses[res.project.id] = res.runtime_status;
    }),
  );
}

export async function deleteProjectById(projectId: string): Promise<void> {
  await kerbApi.removeProject(projectId);
  setAppStore(
    produce((draft) => {
      draft.projects = draft.projects.filter((p) => p.id !== projectId);
      delete draft.runtimeStatuses[projectId];
      const removedTaskIds = new Set(
        draft.tasks.filter((t) => t.project_id === projectId).map((t) => t.id),
      );
      draft.tasks = draft.tasks.filter((t) => t.project_id !== projectId);
      draft.coordinatorEvents = draft.coordinatorEvents.filter(
        (e) => e.project_id !== projectId,
      );
      for (const tid of removedTaskIds) {
        delete draft.taskDetails[tid];
      }
      if (draft.activeProjectId === projectId) {
        draft.activeProjectId = "all";
      }
      if (draft.dispatchProjectId === projectId) {
        draft.dispatchProjectId = draft.projects[0]?.id ?? null;
      }
      if (removedTaskIds.has(draft.activeId)) {
        draft.activeId = "coordinator";
      }
    }),
  );
}

export async function cancelActiveTask(taskId: string): Promise<void> {
  const env = await kerbApi.cancelTask(taskId);
  applyEnvelope(env);
}

export async function simulateAlert(kind = "blocked_quota", taskId?: string): Promise<void> {
  const fallbackTaskId =
    taskId ??
    visibleTasks().find((t) => t.state === "blocked" || t.state === "running")?.id ??
    visibleTasks()[0]?.id;
  const env = await kerbApi.simulateEvent(kind, fallbackTaskId);
  applyEnvelope(env);
  if (env.task) {
    await ensureTaskDetail(env.task.id);
  }
}

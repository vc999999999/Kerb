import { createStore, produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import type {
  BlockedKind,
  DiffFileSnapshot,
  GlobalSettings,
  HarnessEvent,
  HubEnvelope,
  PlanPreviewPayload,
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
  mode: "live" | "demo";
  actionError: string | null;
  loading: boolean;
  error: string | null;
  theme: "carbon" | "paper";
  projects: Project[];
  activeProjectId: string; // "all" or project.id
  dispatchProjectId: string | null;
  globalSettings: GlobalSettings | null;
  defaultRuntimeStatus: RuntimeStatus | null;
  runtimeStatuses: Record<string, RuntimeStatus>;
  tasks: Task[];
  coordinatorEvents: HarnessEvent[];
  taskDetails: Record<string, TaskDetail>;
  activeId: string | null; // task.id or null (Agent Home / New Conversation)
  runningCollapsed: boolean;
  archiveCollapsed: boolean;
  paletteOpen: boolean;
  homeTemplate: string | null;
  homePlanMode: boolean;
  activePlanSession: {
    projectId: string;
    plan: PlanPreviewPayload;
    dispatchedTaskIds: string[] | null;
  } | null;
  queuedFollowUps: Record<string, string>;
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
const AUTO_ADAPTER_KEY = "kerb-auto-adapter-done";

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
  mode: "live",
  actionError: null,
  error: null,
  theme: "carbon",
  projects: [],
  activeProjectId: "all",
  dispatchProjectId: null,
  globalSettings: null,
  defaultRuntimeStatus: null,
  runtimeStatuses: {},
  tasks: [],
  coordinatorEvents: [],
  taskDetails: {},
  activeId: null,
  runningCollapsed: false,
  archiveCollapsed: true,
  paletteOpen: false,
  homeTemplate: null,
  homePlanMode: false,
  activePlanSession: null,
  queuedFollowUps: {},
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
  if (appStore.mode !== "live") return false;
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
  if (appStore.activeId !== null) {
    const cur = appStore.tasks.find((t) => t.id === appStore.activeId);
    if (cur && projectId !== "all" && cur.project_id !== projectId) {
      selectNextAttentionTask(cur.id, projectId);
    }
  }
}

export function selectNextAttentionTask(
  excludeTaskId?: string,
  scopeProjectId?: string,
): void {
  const scope = scopeProjectId ?? appStore.activeProjectId;
  const candidates = appStore.tasks.filter(
    (t) =>
      t.id !== excludeTaskId &&
      (scope === "all" || t.project_id === scope) &&
      t.state !== "merged" &&
      t.state !== "archived",
  );
  const next =
    candidates.find((t) => t.state === "blocked" || t.state === "failed") ??
    candidates.find((t) => t.state === "done") ??
    null;
  if (next) {
    void selectTask(next.id, false);
  } else {
    setAppStore("activeId", null);
  }
}

export function openNewConversation(opts?: {
  template?: string | null;
  planMode?: boolean;
}): void {
  setAppStore({
    activeId: null,
    homeTemplate: opts?.template ?? null,
    homePlanMode: Boolean(opts?.planMode),
    activePlanSession: null,
  });
  queueMicrotask(() => {
    document.getElementById("agentComposer")?.focus();
  });
}

export function openNewTaskModal(opts?: {
  template?: string | null;
  planMode?: boolean;
}): void {
  openNewConversation(opts);
}

export function queueTaskFollowUp(taskId: string, body: string): void {
  setAppStore("queuedFollowUps", taskId, body);
}

export function clearQueuedFollowUp(taskId: string): void {
  setAppStore(
    produce((draft) => {
      delete draft.queuedFollowUps[taskId];
    }),
  );
}

export async function replyCustomToDecision(
  taskId: string,
  body: string,
): Promise<void> {
  const clean = body.trim();
  if (!clean) return;
  const task = appStore.tasks.find((t) => t.id === taskId);
  if (!task) return;
  if (
    task.state === "running" ||
    task.state === "queued" ||
    task.state === "reviewing"
  ) {
    queueTaskFollowUp(taskId, clean);
    return;
  }
  await sendMessageToTask(taskId, clean);
}

export function applyTheme(theme: "carbon" | "paper"): void {
  document.documentElement.dataset.theme = theme;
  setAppStore("theme", theme);
  if (appStore.mode === "demo") return;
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

export function showActionError(err: unknown): void {
  setAppStore("actionError", err instanceof Error ? err.message : String(err));
}

// IPC responses and event broadcasts can arrive in either order.
const latestSequence = new Map<string, number>();

export function applyEnvelope(env: HubEnvelope): void {
  const key = env.event.task_id ?? "coordinator";
  const latest = latestSequence.get(key) ?? -1;
  if (env.event.seq > latest) latestSequence.set(key, env.event.seq);
  if (env.task && env.event.seq > latest) {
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

  if (env.toast && env.event.seq > latest) {
    pushToast(env.toast);
  }

  // Drain any queued follow-up once an active task pauses or finishes
  if (
    env.task &&
    (env.task.state === "done" ||
      env.task.state === "blocked" ||
      env.task.state === "failed")
  ) {
    const queued = appStore.queuedFollowUps[env.task.id];
    if (queued) {
      clearQueuedFollowUp(env.task.id);
      void sendMessageToTask(env.task.id, queued).catch(showActionError);
    }
  }
}

export async function refreshAllRuntimeStatuses(): Promise<void> {
  if (appStore.mode !== "live") return;
  try {
    const [map, fallback] = await Promise.all([
      kerbApi.getAllRuntimeStatuses(),
      kerbApi.getRuntimeStatus(),
    ]);
    setAppStore({
      runtimeStatuses: map,
      defaultRuntimeStatus: fallback,
    });
  } catch {
    // ignore runtime probe failures
  }
}

export async function bootstrapApp(): Promise<void> {
  try {
    const boot = await kerbApi.getBootstrapState();
    setAppStore(
      produce((draft) => {
        draft.mode = boot.mode;
        draft.projects = boot.projects;
        draft.activeProjectId = "all";
        draft.dispatchProjectId = boot.projects[0]?.id ?? null;
        draft.globalSettings = boot.global_settings;
        draft.tasks = boot.tasks;
        draft.coordinatorEvents = boot.coordinator_events;
        draft.loading = false;
      }),
    );

    applyTheme(boot.mode === "demo" ? "carbon" : loadInitialTheme());
    await refreshAllRuntimeStatuses();

    // Auto-select an installed CLI on first Live boot when default `opencode` is absent
    if (boot.mode === "live") {
      try {
        const alreadyAuto = localStorage.getItem(AUTO_ADAPTER_KEY);
        const rt = appStore.defaultRuntimeStatus;
        if (
          !alreadyAuto &&
          rt &&
          boot.global_settings.default_adapter === "opencode" &&
          !boot.global_settings.opencode_bin.trim() &&
          !rt.opencode_available &&
          (rt.claude_available || rt.codex_available)
        ) {
          const picked = rt.claude_available ? "claude_code" : "codex";
          const res = await kerbApi.updateGlobalSettings({
            ...boot.global_settings,
            default_adapter: picked,
            model_label: picked === "codex" ? "Codex CLI 默认" : "Claude Code 默认",
          });
          setAppStore({
            globalSettings: res.global_settings,
            defaultRuntimeStatus: res.runtime_status,
          });
          localStorage.setItem(AUTO_ADAPTER_KEY, "1");
        }
      } catch {
        // ignore auto-detect failures
      }
    }

    // Always land on Agent Home if there are multiple Needs You blockers (for Ask Deck),
    // otherwise open the single active task or stay on clean Agent Home.
    const attention = boot.tasks.filter(
      (t) => t.state === "blocked" || t.state === "failed",
    );
    if (attention.length >= 2) {
      setAppStore("activeId", null);
    } else if (attention.length === 1) {
      await selectTask(attention[0].id, false);
    } else {
      const firstDone = boot.tasks.find((t) => t.state === "done");
      if (firstDone) {
        await selectTask(firstDone.id, false);
      } else {
        setAppStore("activeId", null);
      }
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
  setAppStore("activeId", null);
}

export function prefillCoordinatorComposer(prefix: string): void {
  const cleaned = prefix.trim();
  if (cleaned === "/plan") {
    openNewTaskModal({ planMode: true });
  } else if (cleaned.startsWith("/")) {
    openNewTaskModal({ template: cleaned.slice(1) });
  } else {
    openNewTaskModal();
  }
}

export async function toggleMute(taskId: string): Promise<void> {
  const updated = await kerbApi.toggleTaskMute(taskId);
  upsertTask(updated);
}

export async function dispatchNewTask(
  prompt: string,
  explicitProjectId?: string,
): Promise<Task[]> {
  let targetProjectId = explicitProjectId ?? effectiveDispatchProject()?.id;
  let cleanPrompt = prompt.trim();

  // Support "@projectName <prompt>" quick routing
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

  if (!targetProjectId) throw new Error("请先添加本地 Git 仓库");
  if (!cleanPrompt) return [];
  const created = await kerbApi.sendCoordinatorMessage(targetProjectId, cleanPrompt);
  for (const task of created) {
    if (!latestSequence.has(task.id)) upsertTask(task);
    await ensureTaskDetail(task.id);
  }
  return created;
}

export async function requestPlanPreview(
  projectId: string,
  prompt: string,
): Promise<PlanPreviewPayload | null> {
  const clean = prompt.trim();
  if (!clean) return null;
  const knownIds = new Set(
    appStore.coordinatorEvents
      .filter((e) => e.kind === "plan_proposed")
      .map((e) => e.event_id),
  );
  const cmd = clean.startsWith("/plan") ? clean : `/plan ${clean}`;
  await kerbApi.sendCoordinatorMessage(projectId, cmd);

  // Pull from live events first (broadcast arrives asynchronously), fallback to bootstrap snapshot
  const findLatest = (events: HarnessEvent[]): PlanPreviewPayload | null => {
    for (let i = events.length - 1; i >= 0; i--) {
      const ev = events[i];
      if (ev.kind === "plan_proposed" && !knownIds.has(ev.event_id) && ev.payload.plan) {
        return ev.payload.plan as unknown as PlanPreviewPayload;
      }
    }
    for (let i = events.length - 1; i >= 0; i--) {
      const ev = events[i];
      if (ev.kind === "plan_proposed" && ev.payload.plan) {
        return ev.payload.plan as unknown as PlanPreviewPayload;
      }
    }
    return null;
  };

  let found = findLatest(appStore.coordinatorEvents);
  if (!found) {
    const boot = await kerbApi.getBootstrapState();
    setAppStore("coordinatorEvents", boot.coordinator_events);
    found = findLatest(boot.coordinator_events);
  }
  return found;
}

export async function ackActiveIfFocused(): Promise<void> {
  if (!document.hasFocus() || !appStore.activeId) return;
  const task = appStore.tasks.find((t) => t.id === appStore.activeId);
  if (task?.unread_alert) {
    const updated = await kerbApi.ackTaskAlert(task.id);
    upsertTask(updated);
  }
}

export async function saveProjectAndGlobalSettings(
  projectId: string | null,
  instructions: string,
  settings: GlobalSettings,
): Promise<void> {
  const updatedProj = projectId
    ? await kerbApi.updateCoordinatorInstructions(projectId, instructions)
    : null;
  const res = await kerbApi.updateGlobalSettings(settings);
  setAppStore(
    produce((draft) => {
      if (updatedProj) {
        const idx = draft.projects.findIndex((p) => p.id === updatedProj.id);
        if (idx !== -1) draft.projects[idx] = updatedProj;
      }
      draft.globalSettings = res.global_settings;
      draft.defaultRuntimeStatus = res.runtime_status;
      draft.settingsModalOpen = false;
    }),
  );
  await refreshAllRuntimeStatuses();
}

export async function retryFailedTask(taskId: string): Promise<void> {
  try {
    const env = await kerbApi.retryTask(taskId);
    applyEnvelope(env);
  } catch (err) {
    showActionError(err);
  }
}

export async function archiveCurrentTask(taskId: string): Promise<void> {
  try {
    const envs = await kerbApi.archiveTask(taskId);
    for (const env of envs) applyEnvelope(env);
    if (appStore.activeId === taskId) {
      selectNextAttentionTask(taskId);
    }
  } catch (err) {
    showActionError(err);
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
  try {
    const env = await kerbApi.resolveDecision(taskId, cardId, kind, actionId, actionLabel);
    applyEnvelope(env);
  } catch (err) {
    showActionError(err);
  }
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
  if (appStore.mode === "live" && existing.length === 0) {
    try {
      const live = await kerbApi.getTaskLiveDiff(taskId);
      setAppStore("drawerLiveFiles", live);
    } catch (err) {
      showActionError(err);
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
): Promise<Task[]> {
  const created = await kerbApi.confirmDispatchPlan(projectId, items, planId);
  for (const t of created) {
    upsertTask(t);
    await ensureTaskDetail(t.id);
  }
  return created;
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
  try {
    const env = await kerbApi.submitReviewComments(taskId);
    applyEnvelope(env);
    closeDiffDrawer();
  } catch (err) {
    showActionError(err);
  }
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
  selectNextAttentionTask(taskId);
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
      if (removedTaskIds.has(draft.activeId ?? "")) {
        draft.activeId = null;
      }
    }),
  );
}

export async function cancelActiveTask(taskId: string): Promise<void> {
  try {
    const env = await kerbApi.cancelTask(taskId);
    applyEnvelope(env);
  } catch (err) {
    showActionError(err);
  }
}

export async function simulateAlert(kind = "blocked_quota", taskId?: string): Promise<void> {
  if (appStore.mode !== "demo") return;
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

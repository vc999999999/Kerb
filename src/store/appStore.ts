import { createStore, produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import type {
  AcceptanceReadyPayload,
  BlockedKind,
  DecisionRequiredPayload,
  DiffFileSnapshot,
  GlobalSettings,
  HarnessEvent,
  HubEnvelope,
  PlanPreviewPayload,
  PlanTaskItem,
  Project,
  RuntimeStatus,
  Task,
  TaskDetail,
  ToastAlert,
} from "../types/protocol";

export interface ToastItem extends ToastAlert {
  paused: boolean;
}

export type FocusCardItem =
  | { kind: "decision"; id: string; task: Task; priority: 0 }
  | { kind: "plan"; id: string; projectId: string; plan: PlanPreviewPayload; priority: 1 }
  | { kind: "acceptance"; id: string; task: Task; priority: 2 };

export type CapsuleItem =
  | FocusCardItem
  | { kind: "running"; id: string; task: Task; priority: 3 };

export interface PlanDraftState {
  items: PlanTaskItem[];
  selectedIds: string[];
  editing: boolean;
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
  activeId: string | null; // kept for legacy compat; Focus Deck drives UI
  runningCollapsed: boolean;
  archiveCollapsed: boolean;
  paletteOpen: boolean;
  quickDispatchOpen: boolean;
  checkpointModalTaskId: string | null;
  discardConfirmTaskId: string | null;
  ambientPopover: null | "running" | "repo" | "demo";
  skippedOrder: Record<string, number>;
  skipSeq: number;
  pinnedFrontId: string | null;
  expandedCardId: string | null;
  runningPulseTick: number;
  planDraft: PlanDraftState | null;
  acceptanceSaveLesson: Record<string, boolean>;
  homeTemplate: string | null;
  homePlanMode: boolean;
  leadViewSinceSeq: number;
  hideAskDeckOnCompose: boolean;
  pendingLeadPrompt: string | null;
  activePlanSession: {
    projectId: string;
    plan: PlanPreviewPayload;
    dispatchedTaskIds: string[] | null;
  } | null;
  queuedFollowUps: Record<string, string>;
  repoModalOpen: boolean;
  settingsModalOpen: boolean;
  settingsInitialTab: "general" | "memory";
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
  quickDispatchOpen: false,
  checkpointModalTaskId: null,
  discardConfirmTaskId: null,
  ambientPopover: null,
  skippedOrder: {},
  skipSeq: 0,
  pinnedFrontId: null,
  expandedCardId: null,
  runningPulseTick: 0,
  planDraft: null,
  acceptanceSaveLesson: {},
  homeTemplate: null,
  homePlanMode: false,
  leadViewSinceSeq: 0,
  hideAskDeckOnCompose: false,
  pendingLeadPrompt: null,
  activePlanSession: null,
  queuedFollowUps: {},
  repoModalOpen: false,
  settingsModalOpen: false,
  settingsInitialTab: "general",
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

export function runningTasks(): Task[] {
  return scopedTasks().filter(
    (t) =>
      t.state === "running" ||
      t.state === "queued" ||
      t.state === "reviewing",
  );
}

export function decisionTasks(): Task[] {
  return scopedTasks().filter(
    (t) => t.state === "blocked" || t.state === "failed",
  );
}

export function readyTasks(): Task[] {
  return scopedTasks().filter((t) => t.state === "done");
}

export function pendingPlanCount(): number {
  const s = appStore.activePlanSession;
  if (!s || s.dispatchedTaskIds) return 0;
  if (appStore.activeProjectId !== "all" && s.projectId !== appStore.activeProjectId) {
    return 0;
  }
  return 1;
}

export function focusQueue(): FocusCardItem[] {
  const items: FocusCardItem[] = [];
  for (const task of decisionTasks()) {
    items.push({ kind: "decision", id: `task:${task.id}`, task, priority: 0 });
  }
  const s = appStore.activePlanSession;
  if (
    s &&
    !s.dispatchedTaskIds &&
    (appStore.activeProjectId === "all" || s.projectId === appStore.activeProjectId)
  ) {
    items.push({
      kind: "plan",
      id: `plan:${s.plan.plan_id}`,
      projectId: s.projectId,
      plan: s.plan,
      priority: 1,
    });
  }
  for (const task of readyTasks()) {
    items.push({ kind: "acceptance", id: `task:${task.id}`, task, priority: 2 });
  }

  const pinned = appStore.pinnedFrontId;
  const skipped = appStore.skippedOrder;
  return items
    .map((item, idx) => ({ item, idx }))
    .sort((a, b) => {
      const aPin = a.item.id === pinned ? -1 : 0;
      const bPin = b.item.id === pinned ? -1 : 0;
      if (aPin !== bPin) return aPin - bPin;

      const aSkip = skipped[a.item.id];
      const bSkip = skipped[b.item.id];
      const aIsSkipped = aSkip !== undefined;
      const bIsSkipped = bSkip !== undefined;
      if (aIsSkipped !== bIsSkipped) return aIsSkipped ? 1 : -1;
      if (aIsSkipped && bIsSkipped) return aSkip - bSkip;

      if (a.item.priority !== b.item.priority) {
        return a.item.priority - b.item.priority;
      }
      return a.idx - b.idx;
    })
    .map((x) => x.item);
}

export function skipCardToBack(cardId: string): void {
  setAppStore(
    produce((draft) => {
      draft.skipSeq += 1;
      draft.skippedOrder[cardId] = draft.skipSeq;
      if (draft.pinnedFrontId === cardId) {
        draft.pinnedFrontId = null;
      }
    }),
  );
}

export function bringCardToFront(cardId: string): void {
  setAppStore(
    produce((draft) => {
      delete draft.skippedOrder[cardId];
      draft.pinnedFrontId = cardId;
    }),
  );
}

export function cycleFocusQueueBack(): void {
  const queue = focusQueue();
  if (queue.length < 2) return;
  const last = queue[queue.length - 1];
  bringCardToFront(last.id);
}

export function projectTaskCounts(projectId: string): {
  decision: number;
  ready: number;
  running: number;
} {
  let decision = 0;
  let ready = 0;
  let running = 0;
  for (const t of appStore.tasks) {
    if (t.project_id !== projectId) continue;
    if (t.state === "blocked" || t.state === "failed") decision += 1;
    else if (t.state === "done") ready += 1;
    else if (t.state === "running" || t.state === "queued" || t.state === "reviewing") {
      running += 1;
    }
  }
  const s = appStore.activePlanSession;
  if (s && !s.dispatchedTaskIds && s.projectId === projectId) {
    decision += 1;
  }
  return { decision, ready, running };
}

export function allCapsules(): CapsuleItem[] {
  const list: CapsuleItem[] = [];
  const s = appStore.activePlanSession;
  if (
    s &&
    !s.dispatchedTaskIds &&
    (appStore.activeProjectId === "all" || s.projectId === appStore.activeProjectId)
  ) {
    list.push({
      kind: "plan",
      id: `plan:${s.plan.plan_id}`,
      projectId: s.projectId,
      plan: s.plan,
      priority: 1,
    });
  }
  for (const task of decisionTasks()) {
    list.push({ kind: "decision", id: `task:${task.id}`, task, priority: 0 });
  }
  for (const task of readyTasks()) {
    list.push({ kind: "acceptance", id: `task:${task.id}`, task, priority: 2 });
  }
  for (const task of runningTasks()) {
    list.push({ kind: "running", id: `task:${task.id}`, task, priority: 3 });
  }
  return list;
}

export function expandedCapsule(): CapsuleItem | null {
  const id = appStore.expandedCardId;
  if (!id) return null;
  return allCapsules().find((c) => c.id === id) ?? null;
}

export function toggleExpandCard(cardId: string): void {
  if (appStore.expandedCardId === cardId) {
    setAppStore("expandedCardId", null);
    return;
  }
  setAppStore("expandedCardId", cardId);
  if (cardId.startsWith("task:")) {
    const taskId = cardId.slice(5);
    void ensureTaskDetail(taskId).then(() => {
      const task = appStore.tasks.find((t) => t.id === taskId);
      if (task?.unread_alert && document.hasFocus()) {
        void kerbApi.ackTaskAlert(taskId).then(upsertTask).catch(() => {});
      }
    });
  }
}

export function collapseExpandedCard(): void {
  setAppStore("expandedCardId", null);
}

export function cycleExpandedCard(delta: 1 | -1): void {
  const list = allCapsules();
  if (list.length === 0) return;
  const curIdx = list.findIndex((c) => c.id === appStore.expandedCardId);
  if (curIdx === -1) {
    const target = delta === 1 ? list[0] : list[list.length - 1];
    toggleExpandCard(target.id);
    return;
  }
  const nextIdx = (curIdx + delta + list.length) % list.length;
  const next = list[nextIdx];
  setAppStore("expandedCardId", next.id);
  if (next.id.startsWith("task:")) {
    void ensureTaskDetail(next.id.slice(5));
  }
}

export async function focusTaskCard(taskId: string): Promise<void> {
  const existing = appStore.tasks.find((t) => t.id === taskId);
  if (
    existing &&
    appStore.activeProjectId !== "all" &&
    appStore.activeProjectId !== existing.project_id
  ) {
    setAppStore("activeProjectId", "all");
  }
  bringCardToFront(`task:${taskId}`);
  setAppStore({
    expandedCardId: `task:${taskId}`,
    ambientPopover: null,
  });
  await ensureTaskDetail(taskId);
  const task = appStore.tasks.find((t) => t.id === taskId);
  if (task?.unread_alert && document.hasFocus()) {
    const updated = await kerbApi.ackTaskAlert(taskId);
    upsertTask(updated);
  }
}

export function focusFirstByKind(kind: "decision" | "acceptance"): void {
  const queue = focusQueue();
  const target =
    kind === "decision"
      ? queue.find((c) => c.kind === "decision" || c.kind === "plan")
      : queue.find((c) => c.kind === "acceptance");
  if (target) {
    bringCardToFront(target.id);
  }
  setAppStore("ambientPopover", null);
}

export function openQuickDispatch(opts?: {
  template?: string | null;
  planMode?: boolean;
}): void {
  setAppStore({
    ambientPopover: null,
    homeTemplate: opts?.template !== undefined ? opts.template : appStore.homeTemplate,
    homePlanMode: opts?.planMode !== undefined ? opts.planMode : appStore.homePlanMode,
    quickDispatchOpen: true,
  });
}

export function closeQuickDispatch(): void {
  setAppStore("quickDispatchOpen", false);
}

export function bumpRunningPulse(): void {
  setAppStore("runningPulseTick", (n) => n + 1);
}

export function setActivePlan(projectId: string, plan: PlanPreviewPayload): void {
  setAppStore({
    activePlanSession: {
      projectId,
      plan,
      dispatchedTaskIds: null,
    },
    planDraft: {
      items: plan.items.map((it) => ({ ...it })),
      selectedIds: plan.items.map((it) => it.id),
      editing: false,
    },
    pinnedFrontId: `plan:${plan.plan_id}`,
  });
}

export async function confirmActivePlan(): Promise<Task[]> {
  const s = appStore.activePlanSession;
  const draft = appStore.planDraft;
  if (!s || !draft) return [];
  const chosen = draft.items.filter((it) => draft.selectedIds.includes(it.id));
  if (chosen.length === 0) return [];
  const created = await confirmPlanItems(s.projectId, chosen, s.plan.plan_id);
  setAppStore(
    produce((st) => {
      if (st.pinnedFrontId === `plan:${s.plan.plan_id}`) {
        st.pinnedFrontId = null;
      }
      if (st.expandedCardId === `plan:${s.plan.plan_id}`) {
        st.expandedCardId = null;
      }
      delete st.skippedOrder[`plan:${s.plan.plan_id}`];
      st.activePlanSession = null;
      st.planDraft = null;
    }),
  );
  bumpRunningPulse();
  return created;
}

export async function cancelActivePlan(): Promise<void> {
  const s = appStore.activePlanSession;
  if (s) {
    try {
      await cancelPlan(s.projectId, s.plan.plan_id);
    } catch {
      // ignore cancel errors so the UI always exits cleanly
    }
  }
  setAppStore(
    produce((st) => {
      if (s && st.pinnedFrontId === `plan:${s.plan.plan_id}`) {
        st.pinnedFrontId = null;
      }
      if (s && st.expandedCardId === `plan:${s.plan.plan_id}`) {
        st.expandedCardId = null;
      }
      if (s) {
        delete st.skippedOrder[`plan:${s.plan.plan_id}`];
      }
      st.activePlanSession = null;
      st.planDraft = null;
    }),
  );
}

export function getUnresolvedDecision(taskId: string): DecisionRequiredPayload | null {
  const detail = appStore.taskDetails[taskId];
  if (!detail) return null;
  const resolved = new Set<string>();
  for (const ev of detail.events) {
    if (ev.kind === "decision_resolved" && typeof ev.payload.card_id === "string") {
      resolved.add(ev.payload.card_id);
    }
  }
  for (let i = detail.events.length - 1; i >= 0; i--) {
    const ev = detail.events[i];
    if (ev.kind !== "decision_required" && ev.kind !== "error") continue;
    const p = ev.payload as unknown as DecisionRequiredPayload;
    if (p?.card_id && !resolved.has(p.card_id)) return p;
  }
  return null;
}

export function getLatestAcceptance(taskId: string): AcceptanceReadyPayload | null {
  const detail = appStore.taskDetails[taskId];
  if (!detail) return null;
  for (let i = detail.events.length - 1; i >= 0; i--) {
    const ev = detail.events[i];
    if (ev.kind === "acceptance_ready") {
      return ev.payload as unknown as AcceptanceReadyPayload;
    }
  }
  return null;
}

export function getLatestConflictFiles(taskId: string): string[] {
  const detail = appStore.taskDetails[taskId];
  if (!detail) return [];
  for (let i = detail.events.length - 1; i >= 0; i--) {
    const ev = detail.events[i];
    if (ev.kind === "conflict_detected") {
      const files = ev.payload.conflict_files;
      if (Array.isArray(files)) {
        return files.map((f) => String(f));
      }
      return [];
    }
  }
  return [];
}

export interface TaskMilestone {
  label: string;
  time: string;
  tone: "done" | "active" | "decision" | "ready";
}

export function taskMilestones(taskId: string): TaskMilestone[] {
  const task = appStore.tasks.find((t) => t.id === taskId);
  if (!task) return [];
  const detail = appStore.taskDetails[taskId];
  const out: TaskMilestone[] = [];
  const fmt = (iso: string) => {
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return iso.slice(11, 16);
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  };

  out.push({
    label: task.branch_name !== "local" ? `Started on ${task.branch_name}` : "Started in workspace",
    time: fmt(task.created_at),
    tone: "done",
  });

  if (detail && detail.checkpoints.length > 0) {
    const latestCp = detail.checkpoints[detail.checkpoints.length - 1];
    out.push({
      label: `Snapshot #${detail.checkpoints.length} · ${latestCp.changed_files_count} files`,
      time: fmt(latestCp.created_at),
      tone: "done",
    });
  }

  if (detail) {
    const conflicts = detail.events.filter((e) => e.kind === "conflict_detected");
    if (conflicts.length > 0) {
      out.push({
        label: "Merge conflict detected",
        time: fmt(conflicts[conflicts.length - 1].timestamp),
        tone: "decision",
      });
    }
  }

  if (task.state === "blocked") {
    const lbl =
      task.blocked_kind === "quota"
        ? "Disk quota exceeded"
        : task.blocked_kind === "permission"
          ? "Awaiting approval"
          : "Awaiting decision";
    out.push({ label: lbl, time: fmt(task.updated_at), tone: "decision" });
  } else if (task.state === "failed") {
    out.push({ label: "Paused after error", time: fmt(task.updated_at), tone: "decision" });
  } else if (task.state === "done") {
    out.push({ label: "Ready to accept", time: fmt(task.updated_at), tone: "ready" });
  } else if (task.state === "running" || task.state === "queued" || task.state === "reviewing") {
    out.push({
      label: task.stage || "Running in slot",
      time: fmt(task.updated_at),
      tone: "active",
    });
  }

  return out.slice(-4);
}

export function shouldSaveAcceptanceLesson(taskId: string): boolean {
  const v = appStore.acceptanceSaveLesson[taskId];
  return v !== false;
}

export function setSaveAcceptanceLesson(taskId: string, save: boolean): void {
  setAppStore("acceptanceSaveLesson", taskId, save);
}

export async function mergeAcceptanceTask(taskId: string): Promise<void> {
  if (appStore.mode === "live" && shouldSaveAcceptanceLesson(taskId)) {
    const acc = getLatestAcceptance(taskId);
    const lesson = acc?.experience_suggestion;
    const task = appStore.tasks.find((t) => t.id === taskId);
    if (lesson && task && lesson.suggested_memory.trim()) {
      try {
        await kerbApi.createMemory({
          project_id: task.project_id,
          category: lesson.suggested_category ?? "metric",
          content: lesson.suggested_memory.trim(),
          source: "experience",
          source_task_id: task.id,
        });
      } catch (err) {
        showActionError(err);
      }
    }
  }
  const envs = await kerbApi.mergeTask(taskId);
  for (const env of envs) applyEnvelope(env);
  closeMergeModal();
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
  openQuickDispatch(opts);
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
      if (task.state === "deleted") {
        draft.tasks = draft.tasks.filter((t) => t.id !== task.id);
        delete draft.taskDetails[task.id];
        return;
      }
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
  const prevState = env.task
    ? appStore.tasks.find((t) => t.id === env.task!.id)?.state
    : undefined;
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

  // Keep capsule expansion, queue ordering and modal cleanup in sync with task transitions
  if (env.task) {
    const tid = env.task.id;
    const cardId = `task:${tid}`;
    const groupOf = (state: string | undefined) => {
      if (state === "blocked" || state === "failed") return "decision";
      if (state === "done") return "ready";
      if (state === "running" || state === "queued" || state === "reviewing") return "running";
      return "gone";
    };
    const prevGroup = prevState ? groupOf(prevState) : null;
    const nextGroup = groupOf(env.task.state);

    if (
      env.task.state === "blocked" ||
      env.task.state === "failed" ||
      env.task.state === "done"
    ) {
      setAppStore(
        produce((draft) => {
          delete draft.skippedOrder[cardId];
          if (draft.expandedCardId === cardId && prevGroup && prevGroup !== nextGroup) {
            draft.expandedCardId = null;
          }
        }),
      );
      if (!appStore.taskDetails[tid]) {
        void ensureTaskDetail(tid);
      }
    } else if (
      env.task.state === "merged" ||
      env.task.state === "archived" ||
      env.task.state === "deleted"
    ) {
      setAppStore(
        produce((draft) => {
          delete draft.skippedOrder[cardId];
          delete draft.acceptanceSaveLesson[tid];
          if (draft.pinnedFrontId === cardId) draft.pinnedFrontId = null;
          if (draft.expandedCardId === cardId) draft.expandedCardId = null;
          if (draft.checkpointModalTaskId === tid) draft.checkpointModalTaskId = null;
          if (draft.discardConfirmTaskId === tid) draft.discardConfirmTaskId = null;
        }),
      );
    } else if (prevGroup && prevGroup !== nextGroup) {
      setAppStore(
        produce((draft) => {
          if (draft.expandedCardId === cardId) {
            draft.expandedCardId = null;
          }
        }),
      );
    }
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

    applyTheme(boot.mode === "demo" ? "paper" : loadInitialTheme());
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
          (rt.codex_available || rt.claude_available)
        ) {
          const picked = rt.codex_available ? "codex" : "claude_code";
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

    // Keep all capsules collapsed by default; preload Decision/Ready details for compact summaries.
    setAppStore({ activeId: null, expandedCardId: null });
    for (const item of focusQueue()) {
      if (item.kind !== "plan") {
        void ensureTaskDetail(item.task.id);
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
    const streamEl = document.querySelector(".transcript");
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
) {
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
  if (!cleanPrompt) throw new Error("请输入任务描述");
  const reply = await kerbApi.sendCoordinatorMessage(targetProjectId, cleanPrompt);
  if (reply.kind === "tasks") {
    for (const task of reply.tasks) {
      if (!latestSequence.has(task.id)) upsertTask(task);
      await ensureTaskDetail(task.id);
    }
  }
  return reply;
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

export async function deleteTaskConversation(taskId: string): Promise<void> {
  try {
    const env = await kerbApi.deleteTask(taskId);
    applyEnvelope(env);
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

export async function quickInitWorkspace(): Promise<Project> {
  const res = await kerbApi.quickInitWorkspace();
  setAppStore(
    produce((draft) => {
      const idx = draft.projects.findIndex((p) => p.id === res.project.id);
      if (idx === -1) {
        draft.projects.push(res.project);
      } else {
        draft.projects[idx] = res.project;
      }
      draft.globalSettings = res.global_settings;
      draft.defaultRuntimeStatus = res.runtime_status;
      draft.runtimeStatuses[res.project.id] = res.runtime_status;
      draft.activeProjectId = res.project.id;
      draft.dispatchProjectId = res.project.id;
    }),
  );
  await refreshAllRuntimeStatuses();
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

export function openSettings(
  tab: "general" | "memory" = "general",
): void {
  setAppStore({ settingsInitialTab: tab, settingsModalOpen: true });
}

export async function cancelActiveTask(taskId: string): Promise<void> {
  try {
    const env = await kerbApi.cancelTask(taskId);
    applyEnvelope(env);
  } catch (err) {
    showActionError(err);
  }
}

export async function steerTaskToSampling(taskId: string, token: string): Promise<void> {
  try {
    const env = await kerbApi.steerTaskSampling(taskId, token);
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

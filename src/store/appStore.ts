import { produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import { appStore, setAppStore } from "./state";
import type { GlobalSettings } from "../types/protocol";
import { errorMessage } from "../utils/errors";
import { refreshAllRuntimeStatuses } from "./projects";
import { allCapsules, attentionCapsules, expandedCapsule, hasTaskCard, type CapsuleItem } from "./selectors";
import { syncLeadPlan } from "./planSessions";
import { ensureTaskDetail, upsertTask } from "./taskEvents";

export { appStore, setAppStore } from "./state";
export { dismissToast, setToastPaused, showActionError } from "./notifications";
export * from "./plans";
export * from "./projects";
export * from "./review";
export {
  activePlanSession,
  allCapsules,
  attentionCapsules,
  decisionTasks,
  expandedCapsule,
  getLatestAcceptance,
  getLatestConflictFiles,
  getUnresolvedDecision,
  pendingPlans,
  projectTaskCounts,
  readyTasks,
  runningTasks,
  taskMilestones,
  type CapsuleItem,
} from "./selectors";
export {
  applyEnvelope,
  cancelActiveTask,
  clearQueuedFollowUp,
  confirmDiscardTask,
  deleteTaskConversation,
  discardTask,
  ensureTaskDetail,
  queueTaskFollowUp,
  replyCustomToDecision,
  resolveDecision,
  retryFailedTask,
  sendMessageToTask,
  simulateAlert,
  steerTaskToSampling,
  upsertTask,
} from "./taskEvents";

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

function applyTheme(theme: "carbon" | "paper"): void {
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

async function loadFocusedTask(taskId: string): Promise<void> {
  await ensureTaskDetail(taskId);
  const task = appStore.tasks.find((t) => t.id === taskId);
  if (task?.unread_alert && document.hasFocus()) {
    upsertTask(await kerbApi.ackTaskAlert(taskId));
  }
}

function preloadCapsule(item: CapsuleItem | undefined): void {
  if (item && item.kind !== "plan") void ensureTaskDetail(item.task.id);
}

export function preloadAttentionNeighbors(): void {
  const attention = attentionCapsules();
  const current = appStore.expandedCardId;
  const idx = attention.findIndex((item) => item.id === current);
  preloadCapsule(attention[idx] ?? attention[0]);
  preloadCapsule(attention[idx + 1] ?? attention[0]);
  if (idx > 0) preloadCapsule(attention[idx - 1]);
}

export function syncAttentionFocus(): void {
  const live = allCapsules();
  const current = live.find((item) => item.id === appStore.expandedCardId) ?? null;
  if (current?.kind === "running") {
    preloadAttentionNeighbors();
    return;
  }
  const attention = attentionCapsules();
  if (current && attention.some((item) => item.id === current.id)) {
    preloadAttentionNeighbors();
    return;
  }
  const next = attention[0] ?? null;
  if ((next?.id ?? null) !== appStore.expandedCardId) {
    setAppStore("expandedCardId", next?.id ?? null);
  }
  if (next?.kind !== "plan" && next) void loadFocusedTask(next.task.id).catch(() => {});
  preloadAttentionNeighbors();
}

export function toggleExpandCard(cardId: string): void {
  if (!allCapsules().some((item) => item.id === cardId)) return;
  if (appStore.whoOpen && appStore.expandedCardId === cardId) {
    closeWho();
    return;
  }
  if (appStore.expandedCardId === cardId) return collapseExpandedCard();
  setAppStore({ expandedCardId: cardId, whoOpen: false });
  if (cardId.startsWith("task:")) void loadFocusedTask(cardId.slice(5)).catch(() => {});
  preloadAttentionNeighbors();
}

export function collapseExpandedCard(): void {
  setAppStore("expandedCardId", null);
  syncAttentionFocus();
}

export function openWho(): void {
  setAppStore({ whoOpen: true, ambientPopover: null });
}

export function closeWho(): void {
  setAppStore("whoOpen", false);
}

export function toggleWho(): void {
  if (appStore.whoOpen) closeWho();
  else openWho();
}

export function cycleExpandedCard(delta: 1 | -1): void {
  const current = expandedCapsule();
  const list = current?.kind === "running" ? allCapsules().filter((item) => item.kind === "running") : attentionCapsules();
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
  preloadAttentionNeighbors();
}

export async function focusTaskCard(taskId: string): Promise<void> {
  const existing = appStore.tasks.find((t) => t.id === taskId);
  if (!existing || !hasTaskCard(existing)) return;
  if (
    appStore.activeProjectId !== "all" &&
    appStore.activeProjectId !== existing.project_id
  ) {
    setAppStore("activeProjectId", "all");
  }

  setAppStore({ expandedCardId: `task:${taskId}`, ambientPopover: null });
  await loadFocusedTask(taskId);
}

async function selectInitialAdapter(settings: GlobalSettings): Promise<void> {
  try {
    if (localStorage.getItem(AUTO_ADAPTER_KEY)) return;
    const runtime = appStore.defaultRuntimeStatus;
    if (!runtime || settings.default_adapter !== "opencode" || settings.opencode_bin.trim()) return;
    if (runtime.opencode_available || (!runtime.codex_available && !runtime.claude_available))
      return;
    const picked = runtime.codex_available ? "codex" : "claude_code";
    const result = await kerbApi.updateGlobalSettings({
      ...settings,
      default_adapter: picked,
      model_label: picked === "codex" ? "Codex CLI 默认" : "Claude Code 默认",
    });
    setAppStore({
      globalSettings: result.global_settings,
      defaultRuntimeStatus: result.runtime_status,
    });
    localStorage.setItem(AUTO_ADAPTER_KEY, "1");
  } catch {
    // Adapter detection is optional during first launch.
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
        draft.planSessions = [];
        draft.loading = false;
      }),
    );

    for (const task of boot.tasks) {
      if (task.squad_phase === "plan_pending") syncLeadPlan(task);
    }
    applyTheme(boot.mode === "demo" ? "paper" : loadInitialTheme());
    await refreshAllRuntimeStatuses();

    if (boot.mode === "live") await selectInitialAdapter(boot.global_settings);
    setAppStore({ expandedCardId: null, whoOpen: false });
    syncAttentionFocus();
  } catch (err) {
    setAppStore({
      loading: false,
      error: errorMessage(err),
    });
  }
}

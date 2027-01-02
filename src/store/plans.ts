import { kerbApi } from "../api/kerb";
import { appStore, setAppStore } from "./state";
import type { Task } from "../types/protocol";
import { activePlanSession, attentionCapsules } from "./selectors";
import { removePlan } from "./planSessions";
import { showActionError } from "./notifications";
import { ensureTaskDetail, upsertTask } from "./taskEvents";

export { setActivePlan } from "./planSessions";

export function openQuickDispatch(opts?: { template?: string | null; planMode?: boolean }): void {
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

function clearPlan(planId: string): void {
  removePlan(planId);
  if (appStore.expandedCardId === `plan:${planId}`) {
    const next = attentionCapsules()[0] ?? null;
    setAppStore("expandedCardId", next?.id ?? null);
  }
}

export function togglePlanEditing(): void {
  const id = activePlanSession()?.plan.plan_id;
  if (id) setAppStore("planSessions", (s) => s.plan.plan_id === id, "draft", "editing", (v) => !v);
}

export async function confirmActivePlan(): Promise<Task[]> {
  const session = activePlanSession();
  if (!session) return [];
  const { draft } = session;
  const chosen = draft.items.filter((item) => draft.selectedIds.includes(item.id));
  if (!chosen.length) return [];
  // Squad confirmation returns the updated Lead, not one task per item.
  const tasks = await kerbApi.confirmDispatchPlan(
    session.projectId,
    chosen,
    session.plan.plan_id,
  );
  for (const task of tasks) {
    upsertTask(task);
    await ensureTaskDetail(task.id);
  }
  clearPlan(session.plan.plan_id);
  return tasks;
}

export async function cancelActivePlan(): Promise<void> {
  const session = activePlanSession();
  if (!session) return;
  try {
    await kerbApi.cancelDispatchPlan(session.projectId, session.plan.plan_id);
    clearPlan(session.plan.plan_id);
  } catch (err) {
    showActionError(err);
  }
}

import { produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import { appStore, setAppStore } from "./state";
import type { PlanPreviewPayload, Task } from "../types/protocol";
import { attentionCapsules } from "./selectors";
import { ensureTaskDetail, upsertTask } from "./taskEvents";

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

export function setActivePlan(projectId: string, plan: PlanPreviewPayload): void {
  setAppStore({
    activePlanSession: {
      projectId,
      plan,
    },
    planDraft: {
      items: plan.items.map((it) => ({ ...it })),
      selectedIds: plan.items.map((it) => it.id),
      editing: false,
    },
  });
}

function clearPlan(planId?: string): void {
  const cardId = planId !== undefined ? `plan:${planId}` : null;
  const wasExpanded = cardId !== null && appStore.expandedCardId === cardId;
  setAppStore(
    produce((draft) => {
      draft.activePlanSession = null;
      draft.planDraft = null;
    }),
  );
  if (wasExpanded) {
    const next = attentionCapsules()[0] ?? null;
    setAppStore("expandedCardId", next?.id ?? null);
  }
}

export function togglePlanEditing(): void {
  setAppStore(
    produce((draft) => {
      if (draft.planDraft) draft.planDraft.editing = !draft.planDraft.editing;
    }),
  );
}

export async function confirmActivePlan(): Promise<Task[]> {
  const session = appStore.activePlanSession;
  const draft = appStore.planDraft;
  if (!session || !draft) return [];
  const chosen = draft.items.filter((item) => draft.selectedIds.includes(item.id));
  if (!chosen.length) return [];
  const created = await kerbApi.confirmDispatchPlan(
    session.projectId,
    chosen,
    session.plan.plan_id,
  );
  for (const task of created) {
    upsertTask(task);
    await ensureTaskDetail(task.id);
  }
  clearPlan(session.plan.plan_id);
  return created;
}

export async function cancelActivePlan(): Promise<void> {
  const session = appStore.activePlanSession;
  if (session) {
    try {
      await kerbApi.cancelDispatchPlan(session.projectId, session.plan.plan_id);
    } catch {
      // The local editor can still close when cancellation fails.
    }
  }
  clearPlan(session?.plan.plan_id);
}

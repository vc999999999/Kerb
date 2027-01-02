import type { HarnessEvent, PlanPreviewPayload, Task } from "../types/protocol";
import { appStore, setAppStore } from "./state";

// Keep edits attached to their own card when another Lead proposes a plan.
export function setActivePlan(projectId: string, plan: PlanPreviewPayload): void {
  if (appStore.planSessions.some((session) => session.plan.plan_id === plan.plan_id)) return;
  const session = {
    projectId,
    plan,
    draft: {
      items: plan.items.map((item) => ({ ...item })),
      selectedIds: plan.items.map((item) => item.id),
      editing: false,
    },
  };
  setAppStore("planSessions", (sessions) => [...sessions, session]);
}

export function removePlan(planId: string): void {
  if (!appStore.planSessions.some((session) => session.plan.plan_id === planId)) return;
  setAppStore("planSessions", (sessions) =>
    sessions.filter((session) => session.plan.plan_id !== planId),
  );
}

function canPropose(task: Task): boolean {
  return !["archived", "merged", "deleted"].includes(task.state) &&
    (!task.squad_phase || task.squad_phase === "scouting" || task.squad_phase === "plan_pending");
}

export function syncPlanEvent(event: HarnessEvent): void {
  if (event.task_id != null && event.task_id !== event.payload.plan_id) return;
  if (event.kind === "plan_confirmed" && typeof event.payload.plan_id === "string") {
    removePlan(event.payload.plan_id);
    return;
  }
  if (event.kind !== "plan_proposed") return;
  const plan = (event.payload.plan ?? event.payload) as Partial<PlanPreviewPayload>;
  if (!plan.plan_id || !Array.isArray(plan.items) || !plan.items.length) return;
  const lead = appStore.tasks.find((task) => task.id === plan.plan_id);
  // Solo previews come from the dispatch reply. A squad preview is asynchronous
  // and may be a coordinator event with no task snapshot in its envelope.
  if (
    !lead || lead.project_id !== event.project_id || lead.parent_task_id != null ||
    lead.squad_role !== "lead" || !canPropose(lead)
  ) return;
  setActivePlan(lead.project_id, plan as PlanPreviewPayload);
}

// A proposal may arrive before the Lead snapshot, including on app restart.
export function syncLeadPlan(task: Task, firstSnapshot = false): void {
  if (task.squad_role !== "lead" || task.parent_task_id != null) return;
  if (!canPropose(task)) return removePlan(task.id);
  if (!firstSnapshot && task.squad_phase !== "plan_pending") return;
  if (appStore.planSessions.some((session) => session.plan.plan_id === task.id)) return;
  const events = appStore.coordinatorEvents;
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i];
    if (event.payload.plan_id !== task.id) continue;
    if (event.kind === "plan_confirmed") return;
    if (event.kind === "plan_proposed") {
      syncPlanEvent(event);
      return;
    }
  }
}

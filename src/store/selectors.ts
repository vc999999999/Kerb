import type {
  AcceptanceReadyPayload,
  DecisionRequiredPayload,
  PlanPreviewPayload,
  Task,
  TaskState,
} from "../types/protocol";
import { t } from "../i18n";
import { formatHHMM } from "../utils/format";
import { appStore } from "./state";

export type CapsuleItem =
  | { kind: "decision"; id: string; task: Task }
  | { kind: "plan"; id: string; projectId: string; plan: PlanPreviewPayload }
  | { kind: "acceptance"; id: string; task: Task }
  | { kind: "running"; id: string; task: Task };

export function taskGroup(state: TaskState) {
  switch (state) {
    case "blocked":
    case "failed":
      return "decision";
    case "done":
      return "ready";
    case "running":
    case "queued":
    case "reviewing":
      return "running";
    case "merged":
    case "archived":
    case "deleted":
      return "gone";
  }
}

// A Lead waiting on its plan is represented by the plan card, never a second
// decision/running card. Children only appear inside Who, even without a parent snapshot.
export function hasTaskCard(task: Task): boolean {
  return (
    task.parent_task_id == null &&
    task.squad_phase !== "stopped" &&
    taskGroup(task.state) !== "gone" &&
    !appStore.planSessions.some((session) => session.plan.plan_id === task.id)
  );
}

export function visibleTasks(): Task[] {
  const scope = appStore.activeProjectId;
  return appStore.tasks.filter((task) =>
    (scope === "all" || task.project_id === scope) && hasTaskCard(task),
  );
}

export function cardGroup(task: Task) {
  if (
    task.state === "done" && task.squad_role === "lead" &&
    task.squad_phase && task.squad_phase !== "ready"
  ) return "running";
  return taskGroup(task.state);
}

export function runningTasks(): Task[] {
  return visibleTasks().filter((task) => cardGroup(task) === "running");
}

export function decisionTasks(): Task[] {
  return visibleTasks().filter((task) => cardGroup(task) === "decision");
}

export function readyTasks(): Task[] {
  return visibleTasks().filter((task) => cardGroup(task) === "ready");
}

export function pendingPlans() {
  const scope = appStore.activeProjectId;
  return appStore.planSessions.filter((session) => scope === "all" || session.projectId === scope);
}

export function activePlanSession() {
  const sessions = pendingPlans();
  return sessions.find((session) => `plan:${session.plan.plan_id}` === appStore.expandedCardId)
    ?? sessions[0];
}

export function projectTaskCounts(projectId: string) {
  const counts = { decision: 0, ready: 0, running: 0 };
  for (const task of appStore.tasks) {
    if (task.project_id !== projectId || !hasTaskCard(task)) continue;
    const group = cardGroup(task);
    if (group !== "gone") counts[group]++;
  }
  counts.decision += appStore.planSessions.filter((session) => session.projectId === projectId).length;
  return counts;
}

export function allCapsules(): CapsuleItem[] {
  const list: CapsuleItem[] = [];
  for (const session of pendingPlans()) {
    const { plan, projectId } = session;
    list.push({ kind: "plan", id: `plan:${plan.plan_id}`, plan, projectId });
  }
  for (const task of decisionTasks()) {
    list.push({ kind: "decision", id: `task:${task.id}`, task });
  }
  for (const task of readyTasks()) {
    list.push({ kind: "acceptance", id: `task:${task.id}`, task });
  }
  for (const task of runningTasks()) {
    list.push({ kind: "running", id: `task:${task.id}`, task });
  }
  return list;
}

/** Cards that need a person: plan gate, decisions, then acceptance. Running stays off this queue. */
export function attentionCapsules(): CapsuleItem[] {
  return allCapsules().filter((item) => item.kind !== "running");
}

export function expandedCapsule(): CapsuleItem | null {
  const id = appStore.expandedCardId;
  if (!id) return null;
  return allCapsules().find((c) => c.id === id) ?? null;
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

interface TaskMilestone {
  label: string;
  time: string;
  tone: "done" | "active" | "decision" | "ready";
}

export function taskMilestones(taskId: string): TaskMilestone[] {
  const task = appStore.tasks.find((t) => t.id === taskId);
  if (!task) return [];
  const detail = appStore.taskDetails[taskId];
  const out: TaskMilestone[] = [];
  out.push({
    label:
      task.branch_name !== "local"
        ? t(`Started on ${task.branch_name}`, `在分支 ${task.branch_name} 启动`)
        : t("Started in workspace", "在工作区启动"),
    time: formatHHMM(task.created_at),
    tone: "done",
  });

  if (detail && detail.checkpoints.length > 0) {
    const latestCp = detail.checkpoints[detail.checkpoints.length - 1];
    out.push({
      label: t(
        `Snapshot #${detail.checkpoints.length} · ${latestCp.changed_files_count} files`,
        `快照 #${detail.checkpoints.length} · ${latestCp.changed_files_count} 个文件`,
      ),
      time: formatHHMM(latestCp.created_at),
      tone: "done",
    });
  }

  if (detail) {
    const conflicts = detail.events.filter((e) => e.kind === "conflict_detected");
    if (conflicts.length > 0) {
      out.push({
        label: t("Merge conflict detected", "检测到合并冲突"),
        time: formatHHMM(conflicts[conflicts.length - 1].timestamp),
        tone: "decision",
      });
    }
  }

  if (task.state === "blocked") {
    const lbl =
      task.blocked_kind === "quota"
        ? t("Disk quota exceeded", "磁盘配额超限")
        : task.blocked_kind === "permission"
          ? t("Awaiting approval", "等待授权确认")
          : t("Awaiting decision", "等待拍板");
    out.push({ label: lbl, time: formatHHMM(task.updated_at), tone: "decision" });
  } else if (task.state === "failed") {
    out.push({
      label: t("Paused after error", "出错已暂停"),
      time: formatHHMM(task.updated_at),
      tone: "decision",
    });
  } else if (task.state === "done") {
    out.push({
      label: t("Ready to accept", "待验收"),
      time: formatHHMM(task.updated_at),
      tone: "ready",
    });
  } else if (taskGroup(task.state) === "running") {
    out.push({
      label: task.stage || t("Running in slot", "槽位执行中"),
      time: formatHHMM(task.updated_at),
      tone: "active",
    });
  }

  return out.slice(-4);
}

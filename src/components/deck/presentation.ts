import { getLatestConflictFiles, getUnresolvedDecision } from "../../store/appStore";
import type { Task } from "../../types/protocol";

export function slotCode(idx: number): string {
  return `S${String(idx + 1).padStart(2, "0")}`;
}

export function decisionKindTag(task: Task): string {
  const conflicts = getLatestConflictFiles(task.id);
  if (task.stage.includes("冲突") || conflicts.length > 0) return "CONFLICT";
  const dec = getUnresolvedDecision(task.id);
  const kind = dec?.kind ?? task.blocked_kind;
  if (kind === "quota") return "QUOTA";
  if (kind === "permission") return "APPROVAL";
  if (kind === "question") return "QUESTION";
  if (task.stage.includes("重启中断")) return "INTERRUPTED";
  return "ERROR";
}

export function decisionTone(task: Task) {
  return task.blocked_kind === "quota" ? "honey" : "peach";
}

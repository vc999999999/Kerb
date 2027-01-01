import { t } from "../../i18n";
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

export function decisionKindLabel(task: Task): string {
  switch (decisionKindTag(task)) {
    case "CONFLICT":
      return t("CONFLICT", "冲突");
    case "QUOTA":
      return t("QUOTA", "配额");
    case "APPROVAL":
      return t("APPROVAL", "审批");
    case "QUESTION":
      return t("QUESTION", "确认");
    case "INTERRUPTED":
      return t("INTERRUPTED", "中断");
    default:
      return t("ERROR", "报错");
  }
}

export function decisionTone(task: Task) {
  return task.blocked_kind === "quota" ? "honey" : "peach";
}

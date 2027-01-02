import { produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import { appStore, setAppStore } from "./state";
import type { BlockedKind, HarnessEvent, HubEnvelope, Task, TaskDetail } from "../types/protocol";
import { errorMessage } from "../utils/errors";
import { pushToast, showActionError } from "./notifications";
import { attentionCapsules, cardGroup, hasTaskCard, taskGroup, visibleTasks } from "./selectors";
import { syncLeadPlan, syncPlanEvent } from "./planSessions";

export function upsertTask(task: Task): void {
  let firstSnapshot = false;
  setAppStore(
    produce((draft) => {
      if (task.state === "deleted") {
        draft.tasks = draft.tasks.filter((t) => t.id !== task.id);
        delete draft.taskDetails[task.id];
        return;
      }
      const idx = draft.tasks.findIndex((t) => t.id === task.id);
      if (idx === -1) {
        firstSnapshot = true;
        draft.tasks.unshift(task);
      } else {
        draft.tasks[idx] = task;
      }
      if (draft.taskDetails[task.id]) {
        draft.taskDetails[task.id].task = task;
      }
    }),
  );
  syncLeadPlan(task, firstSnapshot);
}

function advanceAttentionIfNeeded(cardId: string): void {
  if (appStore.expandedCardId !== cardId) return;
  const next = attentionCapsules()[0] ?? null;
  setAppStore("expandedCardId", next?.id ?? null);
}

type PendingDetail = {
  request: Promise<TaskDetail | null>;
  events: HarnessEvent[];
};

const pendingDetails = new Map<string, PendingDetail>();

export function ensureTaskDetail(taskId: string): Promise<TaskDetail | null> {
  const cached = appStore.taskDetails[taskId];
  if (cached) return Promise.resolve(cached);
  const pending = pendingDetails.get(taskId);
  if (pending) return pending.request;

  const events: HarnessEvent[] = [];
  const request = kerbApi
    .getTaskDetail(taskId)
    .then((detail) => {
      // The IPC result may race with task broadcasts or deletion. Keep the
      // current task snapshot and replay events received during the request.
      const current = appStore.tasks.find((task) => task.id === taskId);
      if (!current) return null;
      setAppStore("taskDetails", taskId, { ...detail, task: current });
      for (const event of events) recordEvent(event);
      return appStore.taskDetails[taskId];
    })
    .catch(() => null)
    .finally(() => pendingDetails.delete(taskId));
  pendingDetails.set(taskId, { request, events });
  return request;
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

export async function replyCustomToDecision(taskId: string, body: string): Promise<void> {
  const clean = body.trim();
  if (!clean) return;
  const task = appStore.tasks.find((t) => t.id === taskId);
  if (!task) return;
  if (taskGroup(task.state) === "running") {
    queueTaskFollowUp(taskId, clean);
    return;
  }
  await sendMessageToTask(taskId, clean);
}

export async function sendMessageToTask(taskId: string, body: string): Promise<void> {
  const env = await kerbApi.sendTaskMessage(taskId, body);
  applyEnvelope(env);
}

function appendCheckpoint(detail: TaskDetail, event: HarnessEvent): void {
  const payload = event.payload;
  const id = typeof payload.checkpoint_id === "string" ? payload.checkpoint_id : event.event_id;
  if (detail.checkpoints.some((cp) => cp.id === id)) return;
  detail.checkpoints.push({
    id,
    task_id: detail.task.id,
    label: String(payload.label ?? "Checkpoint"),
    git_tree_oid: String(payload.git_tree_oid ?? "tree:000000"),
    session_anchor: typeof payload.session_anchor === "string" ? payload.session_anchor : null,
    changed_files_count: Number(payload.changed_files_count ?? 0),
    disk_delta_bytes: Number(payload.disk_delta_bytes ?? 0),
    created_at: event.timestamp,
  });
}

function recordEvent(event: HarnessEvent): void {
  if (event.task_id !== null && !appStore.taskDetails[event.task_id]) {
    pendingDetails.get(event.task_id)?.events.push(event);
  }
  setAppStore(
    produce((draft) => {
      const detail = event.task_id === null ? null : draft.taskDetails[event.task_id];
      const history = event.task_id === null ? draft.coordinatorEvents : detail?.events;
      if (!history || history.some((item) => item.event_id === event.event_id)) return;
      const next = history.findIndex((item) => item.seq > event.seq);
      if (next < 0) history.push(event);
      else history.splice(next, 0, event);
      if (!detail) return;
      if (event.kind === "checkpoint_created") appendCheckpoint(detail, event);
      if (event.kind === "review_comments_sent") {
        const entries: unknown = event.payload.comments;
        if (!Array.isArray(entries)) return;
        const sentIds = new Set(entries.map((entry) => entry?.id));
        for (const comment of detail.review_comments) {
          if (comment.status === "draft" && sentIds.has(comment.id)) comment.status = "sent";
        }
      }
    }),
  );
}

function syncTaskCard(task: Task, previous: Task | undefined): void {
  const id = task.id;
  const cardId = `task:${id}`;
  const group = cardGroup(task);
  const changedGroup = previous !== undefined && cardGroup(previous) !== group;
  if (group === "gone") {
    setAppStore(
      produce((draft) => {
        if (draft.checkpointModalTaskId === id) draft.checkpointModalTaskId = null;
        if (draft.discardConfirmTaskId === id) {
          draft.discardConfirmTaskId = null;
          draft.discardForceArmed = false;
          draft.discardConfirmBusy = false;
        }
      }),
    );
    advanceAttentionIfNeeded(cardId);
    return;
  }

  if (changedGroup) advanceAttentionIfNeeded(cardId);
  if (group !== "decision" && group !== "ready") return;
  if (!appStore.taskDetails[id]) void ensureTaskDetail(id);
  const queued = appStore.queuedFollowUps[id];
  if (queued) {
    clearQueuedFollowUp(id);
    void sendMessageToTask(id, queued).catch(showActionError);
  }
}

// Both IPC replies and broadcasts carry events. Only newer snapshots update
// the task list and publish notifications. History is deduplicated by event ID.
const latestSequence = new Map<string, number>();

export function applyEnvelope({ event, task, toast }: HubEnvelope): void {
  const key = event.task_id ?? "coordinator";
  const isNew = event.seq > (latestSequence.get(key) ?? -1);
  const previous = appStore.tasks.find((t) => t.id === (task?.id ?? event.task_id));
  if (isNew) {
    latestSequence.set(key, event.seq);
    if (task) upsertTask(task);
  }
  recordEvent(event);
  if (!isNew || (task ?? previous)?.parent_task_id != null) return;
  if (event.kind === "plan_proposed" || event.kind === "plan_confirmed") syncPlanEvent(event);
  if (toast && (event.task_id == null || event.task_id === toast.task_id)) pushToast(toast);
  if (task && (taskGroup(task.state) === "gone" || hasTaskCard(task))) {
    syncTaskCard(task, previous);
  }
}

async function runTaskAction(request: () => Promise<HubEnvelope>): Promise<void> {
  try {
    applyEnvelope(await request());
  } catch (err) {
    showActionError(err);
  }
}

export function retryFailedTask(taskId: string) {
  return runTaskAction(() => kerbApi.retryTask(taskId));
}

export async function deleteTaskConversation(taskId: string, force = false): Promise<void> {
  applyEnvelope(await kerbApi.deleteTask(taskId, force));
}

/** Stable text the backend prefixes to a refused delete; matched instead of display copy. */
export const DIRTY_WORKTREE_MARKER = "[dirty_worktree]";

/**
 * Discarding never forces its way past uncommitted work on the first attempt. When the
 * backend refuses because the worktree is dirty, the caller must come back with `force`.
 */
export async function discardTask(taskId: string, force: boolean): Promise<"deleted" | "dirty"> {
  try {
    await deleteTaskConversation(taskId, force);
    return "deleted";
  } catch (err) {
    if (!force && errorMessage(err).includes(DIRTY_WORKTREE_MARKER)) return "dirty";
    throw err;
  }
}

/** Shared by the discard modal and keyboard confirm so both keep the dialog open until the backend answers. */
export async function confirmDiscardTask(): Promise<void> {
  const taskId = appStore.discardConfirmTaskId;
  if (!taskId || appStore.discardConfirmBusy) return;
  setAppStore("discardConfirmBusy", true);
  try {
    const result = await discardTask(taskId, appStore.discardForceArmed);
    if (result === "dirty") {
      setAppStore("discardForceArmed", true);
    } else {
      setAppStore({ discardConfirmTaskId: null, discardForceArmed: false });
    }
  } catch (err) {
    setAppStore("discardForceArmed", false);
    showActionError(err);
  } finally {
    setAppStore("discardConfirmBusy", false);
  }
}

export function cancelActiveTask(taskId: string) {
  return runTaskAction(() => kerbApi.cancelTask(taskId));
}

export function steerTaskToSampling(taskId: string, token: string) {
  return runTaskAction(() => kerbApi.steerTaskSampling(taskId, token));
}

export function resolveDecision(
  taskId: string,
  cardId: string,
  kind: BlockedKind,
  actionId: string,
  actionLabel: string,
) {
  return runTaskAction(() => kerbApi.resolveDecision(taskId, cardId, kind, actionId, actionLabel));
}

export async function simulateAlert(kind = "blocked_quota", taskId?: string): Promise<void> {
  if (appStore.mode !== "demo") return;
  const tasks = visibleTasks();
  const fallbackTaskId = taskId
    ? tasks.find((task) => task.id === taskId)?.id
    : (tasks.find((t) => t.state === "blocked" || t.state === "running") ?? tasks[0])?.id;
  if (!fallbackTaskId) return;
  const env = await kerbApi.simulateEvent(kind, fallbackTaskId);
  applyEnvelope(env);
  if (env.task) {
    await ensureTaskDetail(env.task.id);
  }
}

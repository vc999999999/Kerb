import { produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import { appStore, setAppStore } from "./state";
import type { DiffFileSnapshot } from "../types/protocol";
import { errorMessage } from "../utils/errors";
import { showActionError } from "./notifications";
import { getLatestAcceptance } from "./selectors";
import { applyEnvelope, ensureTaskDetail } from "./taskEvents";

/** Stable text the backend prefixes to a merge refused by the Vault Guard secret check. */
export const MERGE_SECRET_MARKER = "[merge_secret]";

export async function mergeAcceptanceTask(taskId: string, force = false): Promise<void> {
  // Captured before the merge: afterwards the acceptance event is gone and the task has moved on.
  const lesson = appStore.mode === "live" ? getLatestAcceptance(taskId)?.experience_suggestion : null;
  const task = appStore.mode === "live" ? appStore.tasks.find((t) => t.id === taskId) : undefined;

  const envs = await kerbApi.mergeTask(taskId, force);
  for (const env of envs) applyEnvelope(env);

  // Only once the merge actually landed. A refused first attempt must not record the
  // experience memory, or confirming the second time would write it twice.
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

/**
 * Two-step merge shared by the acceptance card and the M shortcut. The first attempt never
 * forces; when the backend refuses because the branch adds a credential-looking file, the
 * task is armed so the next confirm may force. The refusal is rethrown so callers can show it.
 */
export async function confirmMergeAcceptanceTask(taskId: string): Promise<void> {
  const force = appStore.mergeSecretArmedTaskId === taskId;
  try {
    await mergeAcceptanceTask(taskId, force);
    setAppStore({ mergeSecretArmedTaskId: null, mergeSecretArmedDetail: null });
  } catch (err) {
    const msg = errorMessage(err);
    const armed = !force && msg.includes(MERGE_SECRET_MARKER);
    setAppStore({
      mergeSecretArmedTaskId: armed ? taskId : null,
      // Keep which path tripped the guard, drop the machine-readable marker.
      mergeSecretArmedDetail: armed ? msg.replace(MERGE_SECRET_MARKER, "").trim() : null,
    });
    throw err;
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

// Each navigation owns its async result. A slower reply must not replace the
// currently selected task or reopen a dismissed drawer.
let drawerRevision = 0;

// `changed_files` (row list) and `diff_files` (drawer) are separate arrays, so
// callers address a file by path; its index is resolved against whichever list
// the drawer ends up rendering.
function fileIndexFor(files: DiffFileSnapshot[], filePath?: string): number {
  if (!filePath) return 0;
  const idx = files.findIndex((f) => f.path === filePath);
  return idx >= 0 ? idx : 0;
}

export async function openDiffDrawer(taskId: string, filePath?: string): Promise<void> {
  const revision = ++drawerRevision;
  await ensureTaskDetail(taskId);
  if (revision !== drawerRevision || !appStore.tasks.some((task) => task.id === taskId)) return;
  const existing = getTaskDiffFiles(taskId);
  setAppStore({
    drawerTaskId: taskId,
    drawerFileIdx: fileIndexFor(existing, filePath),
    drawerLiveFiles: null,
    drawerCheckpoint: null,
    draftCommentLine: null,
  });
  if (appStore.mode === "live" && existing.length === 0) {
    try {
      const live = await kerbApi.getTaskLiveDiff(taskId);
      if (revision === drawerRevision) {
        setAppStore({ drawerLiveFiles: live, drawerFileIdx: fileIndexFor(live, filePath) });
      }
    } catch (err) {
      if (revision === drawerRevision) showActionError(err);
    }
  }
}

export async function refreshLiveDiff(taskId: string): Promise<void> {
  if (appStore.drawerTaskId !== taskId) return;
  const revision = ++drawerRevision;
  const before = appStore.drawerLiveFiles ?? getTaskDiffFiles(taskId);
  const keepPath = before[appStore.drawerFileIdx]?.path;
  const live = await kerbApi.getTaskLiveDiff(taskId);
  if (revision !== drawerRevision || appStore.drawerTaskId !== taskId) return;
  setAppStore({
    drawerLiveFiles: live,
    drawerFileIdx: fileIndexFor(live, keepPath),
    drawerCheckpoint: null,
  });
}

export async function openCheckpointDiff(
  taskId: string,
  checkpointId: string,
  label: string,
): Promise<void> {
  const revision = ++drawerRevision;
  const files = await kerbApi.diffCheckpoint(taskId, checkpointId);
  if (revision !== drawerRevision || !appStore.tasks.some((task) => task.id === taskId)) return;
  setAppStore({
    drawerTaskId: taskId,
    drawerFileIdx: 0,
    drawerCheckpoint: { id: checkpointId, label, files },
    draftCommentLine: null,
  });
}

export async function rollbackToCheckpoint(taskId: string, checkpointId: string): Promise<void> {
  const env = await kerbApi.restoreCheckpoint(taskId, checkpointId);
  applyEnvelope(env);
}

export function closeDiffDrawer(): void {
  ++drawerRevision;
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
  const revision = drawerRevision;
  const saved = await kerbApi.saveReviewComment(taskId, filePath, lineNumber, "new", body);
  setAppStore(
    produce((draft) => {
      const detail = draft.taskDetails[taskId];
      if (detail) {
        detail.review_comments.push(saved);
      }
      if (revision === drawerRevision && draft.drawerTaskId === taskId) {
        draft.draftCommentLine = null;
      }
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
  const revision = drawerRevision;
  try {
    const env = await kerbApi.submitReviewComments(taskId);
    applyEnvelope(env);
    if (revision === drawerRevision && appStore.drawerTaskId === taskId) closeDiffDrawer();
  } catch (err) {
    showActionError(err);
  }
}

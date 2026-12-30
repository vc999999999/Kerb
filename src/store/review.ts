import { produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import { appStore, setAppStore } from "./state";
import type { DiffFileSnapshot } from "../types/protocol";
import { showActionError } from "./notifications";
import { getLatestAcceptance } from "./selectors";
import { applyEnvelope, ensureTaskDetail } from "./taskEvents";

export async function mergeAcceptanceTask(taskId: string): Promise<void> {
  if (appStore.mode === "live") {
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

export async function openDiffDrawer(taskId: string, fileIdx = 0): Promise<void> {
  const revision = ++drawerRevision;
  await ensureTaskDetail(taskId);
  if (revision !== drawerRevision || !appStore.tasks.some((task) => task.id === taskId)) return;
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
      if (revision === drawerRevision) setAppStore("drawerLiveFiles", live);
    } catch (err) {
      if (revision === drawerRevision) showActionError(err);
    }
  }
}

export async function refreshLiveDiff(taskId: string): Promise<void> {
  if (appStore.drawerTaskId !== taskId) return;
  const revision = ++drawerRevision;
  const live = await kerbApi.getTaskLiveDiff(taskId);
  if (revision !== drawerRevision || appStore.drawerTaskId !== taskId) return;
  setAppStore({
    drawerLiveFiles: live,
    drawerFileIdx: 0,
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

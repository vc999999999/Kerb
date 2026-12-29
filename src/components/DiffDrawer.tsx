import { createSignal, Show } from "solid-js";
import {
  appStore,
  closeDiffDrawer,
  getTaskDiffFiles,
  refreshLiveDiff,
  showActionError,
  submitAllReviewComments,
} from "../store/appStore";
import { InlineDiffView } from "./InlineDiffView";

export function DiffDrawer() {
  const [refreshing, setRefreshing] = createSignal(false);

  const task = () =>
    appStore.drawerTaskId
      ? appStore.tasks.find((t) => t.id === appStore.drawerTaskId) ?? null
      : null;

  const isCheckpointMode = () => appStore.drawerCheckpoint !== null;

  const files = () =>
    appStore.drawerCheckpoint
      ? appStore.drawerCheckpoint.files
      : appStore.drawerLiveFiles
        ? appStore.drawerLiveFiles
        : task()
          ? getTaskDiffFiles(task()!.id)
          : [];

  const draftCount = () => {
    const t = task();
    if (!t) return 0;
    return (appStore.taskDetails[t.id]?.review_comments ?? []).filter(
      (c) => c.status === "draft",
    ).length;
  };

  const handleRefreshLive = async () => {
    const t = task();
    if (!t) return;
    setRefreshing(true);
    try {
      await refreshLiveDiff(t.id);
    } catch (err) {
      showActionError(err);
    } finally {
      setRefreshing(false);
    }
  };

  return (
    <Show when={task()}>
      {(t) => (
        <div
          class="drawer-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) closeDiffDrawer();
          }}
        >
          <div class="drawer">
            <div class="drawer-head">
              <div>
                <div class="drawer-title">
                  {isCheckpointMode()
                    ? `Snapshot · ${appStore.drawerCheckpoint!.label}`
                    : `Changes · ${t().title}`}
                </div>
                <div class="drawer-subtitle">
                  {isCheckpointMode() ? "Read-only snapshot diff" : "Hover a line and click + to comment"}
                </div>
              </div>
              <div style={{ display: "flex", gap: "8px", "align-items": "center" }}>
                <Show when={!isCheckpointMode() && draftCount() > 0}>
                  <button
                    class="btn danger sm"
                    onClick={() => void submitAllReviewComments(t().id)}
                  >
                    Send {draftCount()} {draftCount() === 1 ? "Comment" : "Comments"}
                  </button>
                </Show>
                <button class="btn ghost sm" onClick={closeDiffDrawer}>
                  Close <span class="kbd">ESC</span>
                </button>
              </div>
            </div>

            <div class="drawer-body">
              <InlineDiffView
                taskId={t().id}
                files={files()}
                initialFileIdx={appStore.drawerFileIdx}
                readOnly={isCheckpointMode()}
                title={isCheckpointMode() ? "Snapshot Diff" : "Changed Files"}
                onRefreshLive={!isCheckpointMode() && appStore.mode === "live" ? () => void handleRefreshLive() : undefined}
                refreshing={refreshing()}
              />
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

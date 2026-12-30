import { createSignal, Show } from "solid-js";
import { t as tr } from "../i18n";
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
                    ? `${tr("Snapshot", "快照")} · ${appStore.drawerCheckpoint!.label}`
                    : `${tr("Changes", "改动")} · ${t().title}`}
                </div>
                <div class="drawer-subtitle">
                  {isCheckpointMode()
                    ? tr("Read-only snapshot diff", "只读快照差异")
                    : tr("Hover a line and click + to comment", "悬停代码行点击 + 添加批注")}
                </div>
              </div>
              <div style={{ display: "flex", gap: "8px", "align-items": "center" }}>
                <Show when={!isCheckpointMode() && draftCount() > 0}>
                  <button
                    class="btn danger sm"
                    onClick={() => void submitAllReviewComments(t().id)}
                  >
                    {tr(
                      `Send ${draftCount()} ${draftCount() === 1 ? "Comment" : "Comments"}`,
                      `发送 ${draftCount()} 条批注`,
                    )}
                  </button>
                </Show>
                <button class="btn ghost sm" onClick={closeDiffDrawer}>
                  {tr("Close", "关闭")} <span class="kbd">ESC</span>
                </button>
              </div>
            </div>

            <div class="drawer-body">
              <InlineDiffView
                taskId={t().id}
                files={files()}
                initialFileIdx={appStore.drawerFileIdx}
                readOnly={isCheckpointMode()}
                title={isCheckpointMode() ? tr("Snapshot Diff", "快照 Diff") : tr("Changed Files", "变更文件")}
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

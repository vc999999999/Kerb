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
                <div style={{ "font-size": "14px", "font-weight": "600" }}>
                  {isCheckpointMode()
                    ? `快照对比 · ${appStore.drawerCheckpoint!.label}`
                    : `代码改动 · ${t().title}`}
                </div>
                <div style={{ "font-size": "11.5px", color: "var(--text-secondary)" }}>
                  {isCheckpointMode() ? "只读快照对比" : "支持悬停代码行点击 + 添加批注"}
                </div>
              </div>
              <div style={{ display: "flex", gap: "8px", "align-items": "center" }}>
                <Show when={!isCheckpointMode() && draftCount() > 0}>
                  <button
                    class="btn danger sm"
                    onClick={() => void submitAllReviewComments(t().id)}
                  >
                    打包 {draftCount()} 条批注打回修改
                  </button>
                </Show>
                <button class="btn ghost sm" onClick={closeDiffDrawer}>
                  关闭 <span class="kbd">ESC</span>
                </button>
              </div>
            </div>

            <div style={{ flex: 1, display: "flex", "flex-direction": "column", "min-height": 0, padding: "12px" }}>
              <InlineDiffView
                taskId={t().id}
                files={files()}
                initialFileIdx={appStore.drawerFileIdx}
                readOnly={isCheckpointMode()}
                title={isCheckpointMode() ? "快照差异" : "文件改动"}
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

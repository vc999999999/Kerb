import { For } from "solid-js";
import {
  archiveCurrentTask,
  openDiffDrawer,
  openMergeModal,
} from "../../store/appStore";
import { formatMB, type AcceptanceReadyPayload } from "../../types/protocol";

export function AcceptanceCard(props: {
  taskId: string;
  branchName: string;
  payload: AcceptanceReadyPayload;
}) {
  const totalAdded = () =>
    props.payload.changed_files.reduce((sum, f) => sum + f.added, 0);
  const totalDeleted = () =>
    props.payload.changed_files.reduce((sum, f) => sum + f.deleted, 0);
  const canInspectDiff = () =>
    (props.payload.diff_files?.length ?? 0) > 0 ||
    props.payload.changed_files.length > 0;

  return (
    <div class="card acceptance">
      <div class="card-banner">
        <span>READY FOR ACCEPTANCE // 验收卡</span>
        <span>{props.branchName}</span>
      </div>
      <div class="card-body">
        <p class="card-summary">{props.payload.summary}</p>
        <div class="metrics-grid">
          <div class="metric-cell">
            <span class="metric-label">FILES</span>
            <span class="metric-val">{props.payload.changed_files.length} 个文件</span>
          </div>
          <div class="metric-cell">
            <span class="metric-label">DIFF</span>
            <span class="metric-val">
              <span class="add-fg">+{totalAdded()}</span> /{" "}
              <span class="del-fg">-{totalDeleted()}</span>
            </span>
          </div>
          <div class="metric-cell">
            <span class="metric-label">TESTS</span>
            <span
              class="metric-val"
              style={{
                color:
                  props.payload.test_status === "failed" ||
                  props.payload.test_status === "error"
                    ? "var(--sig-blocked)"
                    : props.payload.test_status === "passed"
                      ? "var(--sig-done)"
                      : "var(--sig-quota)",
              }}
            >
              {props.payload.test_label ?? props.payload.test_status.toUpperCase()}
            </span>
          </div>
          <div class="metric-cell">
            <span class="metric-label">DISK USAGE</span>
            <span class="metric-val">{formatMB(props.payload.disk_usage_bytes)}</span>
          </div>
        </div>
        <div class="file-list">
          <For each={props.payload.changed_files}>
            {(file, idx) => (
              <div
                class="file-row"
                onClick={() => {
                  if (canInspectDiff()) void openDiffDrawer(props.taskId, idx());
                }}
              >
                <span>{file.path}</span>
                <span>
                  <span class="add-fg">+{file.added}</span>{" "}
                  <span class="del-fg">-{file.deleted}</span>
                </span>
              </div>
            )}
          </For>
        </div>
        <div class="card-actions">
          <button
            class="btn primary"
            disabled={!canInspectDiff()}
            onClick={() => void openDiffDrawer(props.taskId, 0)}
          >
            审阅 Diff &amp; 行内批注 <span class="kbd">D</span>
          </button>
          <button class="btn done" onClick={() => openMergeModal(props.taskId)}>
            合并回 main 并回收 <span class="kbd">M</span>
          </button>
          <button
            class="btn ghost"
            onClick={() => void archiveCurrentTask(props.taskId)}
          >
            放弃归档
          </button>
        </div>
      </div>
    </div>
  );
}

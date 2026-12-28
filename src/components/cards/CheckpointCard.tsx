import { createSignal, Show } from "solid-js";
import { openCheckpointDiff, rollbackToCheckpoint } from "../../store/appStore";
import { formatMB, type CheckpointCreatedPayload } from "../../types/protocol";

export function CheckpointCard(props: {
  taskId: string;
  index: number;
  payload: CheckpointCreatedPayload;
}) {
  const [confirming, setConfirming] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [notice, setNotice] = createSignal<string | null>(null);

  const num = () => props.payload.sequence_num ?? props.index;
  const shortOid = () => props.payload.git_tree_oid.slice(0, 11);

  const handleDiff = async () => {
    setBusy(true);
    setNotice(null);
    try {
      await openCheckpointDiff(
        props.taskId,
        props.payload.checkpoint_id,
        `CP #${num()} · ${props.payload.label}`,
      );
    } catch (err) {
      setNotice(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleRollback = async () => {
    setBusy(true);
    setNotice(null);
    try {
      await rollbackToCheckpoint(props.taskId, props.payload.checkpoint_id);
      setConfirming(false);
    } catch (err) {
      setNotice(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
      <div class="checkpoint">
        <div class="cp-left">
          <span class="cp-tag">◈ CP #{num()}</span>
          <strong>{props.payload.label}</strong>
          <span style={{ color: "var(--text-secondary)" }}>
            {shortOid()} · {props.payload.changed_files_count} files · +
            {formatMB(props.payload.disk_delta_bytes)}
          </span>
        </div>
        <div style={{ display: "flex", gap: "6px" }}>
          <button
            class="btn ghost"
            disabled={busy()}
            onClick={() => void handleDiff()}
            title="查看与上个快照节点的 Diff"
          >
            Diff
          </button>
          <Show
            when={confirming()}
            fallback={
              <button
                class="btn ghost"
                disabled={busy()}
                onClick={() => {
                  setNotice(null);
                  setConfirming(true);
                }}
              >
                回退
              </button>
            }
          >
            <button
              class="btn danger"
              disabled={busy()}
              onClick={() => void handleRollback()}
            >
              确认回退
            </button>
            <button
              class="btn ghost"
              disabled={busy()}
              onClick={() => setConfirming(false)}
            >
              取消
            </button>
          </Show>
        </div>
      </div>
      <Show when={notice()}>
        <div
          class="mono"
          style={{
            "font-size": "11px",
            color: "var(--sig-quota)",
            "padding-left": "4px",
          }}
        >
          {notice()}
        </div>
      </Show>
    </div>
  );
}

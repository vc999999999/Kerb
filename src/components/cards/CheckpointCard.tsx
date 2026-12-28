import { createSignal, Show } from "solid-js";
import { appStore, openCheckpointDiff, rollbackToCheckpoint } from "../../store/appStore";
import type { CheckpointCreatedPayload } from "../../types/protocol";
import { HoldConfirmButton } from "../ui/HoldConfirmButton";

export function CheckpointCard(props: {
  taskId: string;
  index: number;
  payload: CheckpointCreatedPayload;
}) {
  const [busy, setBusy] = createSignal(false);
  const [notice, setNotice] = createSignal<string | null>(null);

  const num = () => props.payload.sequence_num ?? props.index;

  const handleDiff = async () => {
    setBusy(true);
    setNotice(null);
    try {
      await openCheckpointDiff(
        props.taskId,
        props.payload.checkpoint_id,
        `快照 #${num()} · ${props.payload.label}`,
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
          <span class="cp-tag">快照 #{num()}</span>
          <span style={{ color: "var(--text-primary)", "font-weight": "500" }}>
            {props.payload.label}
          </span>
          <span style={{ color: "var(--text-muted)", "font-size": "11px" }}>
            {props.payload.changed_files_count} 个文件
          </span>
        </div>
        <div style={{ display: "flex", gap: "6px", "align-items": "center" }}>
          <button
            class="btn ghost sm"
            disabled={busy() || appStore.mode === "demo"}
            onClick={() => void handleDiff()}
          >
            差异
          </button>
          <HoldConfirmButton
            label="长按回退"
            holdingLabel="松开取消…"
            disabled={busy() || appStore.mode === "demo"}
            onConfirm={() => handleRollback()}
          />
        </div>
      </div>
      <Show when={notice()}>
        <div style={{ "font-size": "11.5px", color: "var(--sig-quota)", "padding-left": "4px" }}>
          {notice()}
        </div>
      </Show>
    </div>
  );
}

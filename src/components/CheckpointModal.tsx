import { createSignal, For, Show } from "solid-js";
import {
  appStore,
  openCheckpointDiff,
  rollbackToCheckpoint,
  setAppStore,
  showActionError,
} from "../store/appStore";
import { formatHHMM } from "../types/protocol";
import { HoldConfirmButton } from "./ui/HoldConfirmButton";

export function CheckpointModal() {
  const [busyId, setBusyId] = createSignal<string | null>(null);

  const task = () =>
    appStore.checkpointModalTaskId
      ? appStore.tasks.find((t) => t.id === appStore.checkpointModalTaskId) ?? null
      : null;

  const checkpoints = () => {
    const t = task();
    if (!t) return [];
    const list = appStore.taskDetails[t.id]?.checkpoints ?? [];
    return [...list].reverse();
  };

  const close = () => setAppStore("checkpointModalTaskId", null);

  const handleDiff = async (taskId: string, cpId: string, label: string) => {
    setBusyId(cpId);
    try {
      close();
      await openCheckpointDiff(taskId, cpId, label);
    } catch (err) {
      showActionError(err);
    } finally {
      setBusyId(null);
    }
  };

  const handleRollback = async (taskId: string, cpId: string) => {
    setBusyId(cpId);
    try {
      await rollbackToCheckpoint(taskId, cpId);
      close();
    } catch (err) {
      showActionError(err);
    } finally {
      setBusyId(null);
    }
  };

  return (
    <Show when={task()}>
      {(t) => (
        <div
          class="modal-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) close();
          }}
        >
          <div class="modal" style={{ width: "min(520px, 92vw)" }}>
            <div class="modal-header">
              <h2 class="modal-title">Checkpoints · {t().title}</h2>
              <button type="button" class="btn ghost sm" onClick={close}>
                Close <span class="kbd">ESC</span>
              </button>
            </div>

            <Show
              when={checkpoints().length > 0}
              fallback={
                <div style={{ "font-size": "13px", color: "var(--text-muted)" }}>
                  No checkpoints available yet.
                </div>
              }
            >
              <div class="checkpoint-modal-list">
                <For each={checkpoints()}>
                  {(cp, idx) => (
                    <div class="checkpoint-modal-row">
                      <div class="checkpoint-modal-info">
                        <div class="checkpoint-modal-label">
                          <span class="mono" style={{ color: "var(--text-muted)", "font-size": "11.5px" }}>
                            #{checkpoints().length - idx()}
                          </span>
                          <span>{cp.label}</span>
                        </div>
                        <div class="checkpoint-modal-meta">
                          <span>{cp.changed_files_count} files</span>
                          <span>·</span>
                          <span class="mono">{formatHHMM(cp.created_at)}</span>
                        </div>
                      </div>

                      <div style={{ display: "flex", gap: "6px", "align-items": "center" }}>
                        <button
                          type="button"
                          class="btn ghost sm"
                          disabled={busyId() !== null || appStore.mode === "demo"}
                          onClick={() => void handleDiff(t().id, cp.id, cp.label)}
                        >
                          Diff
                        </button>
                        <HoldConfirmButton
                          label="Hold to Rollback"
                          holdingLabel="Keep holding…"
                          disabled={busyId() !== null || appStore.mode === "demo"}
                          onConfirm={() => handleRollback(t().id, cp.id)}
                        />
                      </div>
                    </div>
                  )}
                </For>
              </div>
            </Show>
          </div>
        </div>
      )}
    </Show>
  );
}

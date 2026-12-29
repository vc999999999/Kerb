import { createSignal, Show } from "solid-js";
import { appStore, deleteTaskConversation, setAppStore } from "../store/appStore";

export function DiscardConfirmModal() {
  const [busy, setBusy] = createSignal(false);

  const task = () =>
    appStore.discardConfirmTaskId
      ? appStore.tasks.find((t) => t.id === appStore.discardConfirmTaskId) ?? null
      : null;

  const close = () => setAppStore("discardConfirmTaskId", null);

  const confirm = async () => {
    const t = task();
    if (!t || busy()) return;
    setBusy(true);
    try {
      await deleteTaskConversation(t.id);
      close();
    } finally {
      setBusy(false);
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
          <div class="modal" style={{ width: "min(440px, 92vw)" }}>
            <div class="modal-header">
              <h2 class="modal-title">Discard Task?</h2>
              <button type="button" class="btn ghost sm" onClick={close}>
                Cancel <span class="kbd">ESC</span>
              </button>
            </div>

            <div style={{ "font-size": "13.5px", color: "var(--text-secondary)", "line-height": "1.6" }}>
              <div>
                Task: <strong style={{ color: "var(--text-primary)" }}>{t().title}</strong>
              </div>
              <Show when={t().branch_name !== "local"}>
                <div>
                  Branch: <span class="mono">{t().branch_name}</span>
                </div>
              </Show>
              <div style={{ "margin-top": "8px", "font-size": "12.5px", color: "var(--text-muted)" }}>
                Stops the task and removes its worktree.
              </div>
            </div>

            <div class="modal-footer">
              <button type="button" class="btn ghost sm" disabled={busy()} onClick={close}>
                Cancel <span class="kbd">ESC</span>
              </button>
              <button
                type="button"
                class="btn danger sm"
                disabled={busy()}
                onClick={() => void confirm()}
              >
                <span>{busy() ? "Cleaning…" : "Discard & Clean"}</span>
                <span class="kbd">X</span>
              </button>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

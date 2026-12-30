import { createSignal, Show } from "solid-js";
import { t as tr } from "../i18n";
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
              <h2 class="modal-title">{tr("Discard Task?", "确认丢弃任务？")}</h2>
              <button type="button" class="btn ghost sm" onClick={close}>
                {tr("Cancel", "取消")} <span class="kbd">ESC</span>
              </button>
            </div>

            <div style={{ "font-size": "13.5px", color: "var(--text-secondary)", "line-height": "1.6" }}>
              <div>
                {tr("Task:", "任务：")} <strong style={{ color: "var(--text-primary)" }}>{t().title}</strong>
              </div>
              <Show when={t().branch_name !== "local"}>
                <div>
                  {tr("Branch:", "分支：")} <span class="mono">{t().branch_name}</span>
                </div>
              </Show>
              <div style={{ "margin-top": "8px", "font-size": "12.5px", color: "var(--text-muted)" }}>
                {tr("Stops the task and removes its worktree.", "将停止该任务并清理对应的 Worktree。")}
              </div>
            </div>

            <div class="modal-footer">
              <button type="button" class="btn ghost sm" disabled={busy()} onClick={close}>
                {tr("Cancel", "取消")} <span class="kbd">ESC</span>
              </button>
              <button
                type="button"
                class="btn danger sm"
                disabled={busy()}
                onClick={() => void confirm()}
              >
                <span>{busy() ? tr("Cleaning…", "清理中…") : tr("Discard & Clean", "丢弃并清理")}</span>
                <span class="kbd">X</span>
              </button>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

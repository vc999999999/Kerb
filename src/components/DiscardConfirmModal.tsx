import { Show } from "solid-js";
import { t as tr } from "../i18n";
import { appStore, confirmDiscardTask, setAppStore } from "../store/appStore";
import { ModalShell } from "./ui/ModalShell";

export function DiscardConfirmModal() {
  // Armed once the backend refused because the worktree holds uncommitted work.
  const armed = () => appStore.discardForceArmed;
  const busy = () => appStore.discardConfirmBusy;

  const task = () =>
    appStore.discardConfirmTaskId
      ? appStore.tasks.find((t) => t.id === appStore.discardConfirmTaskId) ?? null
      : null;

  const close = () => {
    if (busy()) return;
    setAppStore({ discardConfirmTaskId: null, discardForceArmed: false });
  };

  return (
    <Show when={task()}>
      {(t) => (
        <ModalShell
          open
          onClose={close}
          width="min(440px, 92vw)"
          closeLabel={tr("Cancel", "取消")}
          title={armed() ? tr("Discard Uncommitted Work?", "丢弃未提交的改动？") : tr("Discard Task?", "确认丢弃任务？")}
          footer={
            <>
              <button type="button" class="btn ghost sm" disabled={busy()} onClick={close}>
                {tr("Cancel", "取消")} <span class="kbd">ESC</span>
              </button>
              <button
                type="button"
                class="btn danger sm"
                disabled={busy()}
                onClick={() => void confirmDiscardTask()}
              >
                <span>
                  {busy()
                    ? tr("Cleaning…", "清理中…")
                    : armed()
                      ? tr("Discard Anyway", "仍要丢弃")
                      : tr("Discard & Clean", "丢弃并清理")}
                </span>
                <span class="kbd">X</span>
              </button>
            </>
          }
        >
          <div style={{ "font-size": "13.5px", color: "var(--text-secondary)", "line-height": "1.6" }}>
            <div>
              {tr("Task:", "任务：")} <strong style={{ color: "var(--text-primary)" }}>{t().title}</strong>
            </div>
            <Show when={t().branch_name !== "local"}>
              <div>
                {tr("Branch:", "分支：")} <span class="mono">{t().branch_name}</span>
              </div>
            </Show>
            <Show
              when={armed()}
              fallback={
                <div style={{ "margin-top": "8px", "font-size": "12.5px", color: "var(--text-muted)" }}>
                  {tr("Stops the task and removes its worktree.", "将停止该任务并清理对应的 Worktree。")}
                </div>
              }
            >
              <div class="composer-inline-error" role="alert" style={{ "margin-top": "8px" }}>
                {tr(
                  "This worktree has uncommitted or untracked changes. Discarding anyway deletes them for good.",
                  "该 Worktree 存在未提交或未跟踪的改动，仍要丢弃将永久删除这些改动。",
                )}
              </div>
            </Show>
          </div>
        </ModalShell>
      )}
    </Show>
  );
}

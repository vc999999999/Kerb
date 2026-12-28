import { For } from "solid-js";
import {
  appStore,
  dismissToast,
  selectTask,
  setToastPaused,
} from "../store/appStore";

export function ToastStack() {
  return (
    <div class="toast-stack">
      <For each={appStore.toasts}>
        {(toast) => (
          <div
            class={`toast ${toast.kind === "quota" ? "quota" : ""}`}
            onMouseEnter={() => setToastPaused(toast.id, true)}
            onMouseLeave={() => setToastPaused(toast.id, false)}
            onClick={() => {
              dismissToast(toast.id);
              void selectTask(toast.task_id);
            }}
          >
            <div class="toast-head">
              <span>{toast.kind === "quota" ? "配额超限" : toast.kind === "permission" ? "需要授权" : "需要处理"}</span>
              <span style={{ color: "var(--text-muted)" }}>查看 →</span>
            </div>
            <div style={{ "font-size": "13px", "font-weight": "600" }}>
              {toast.title}
            </div>
            <div style={{ "font-size": "12px", color: "var(--text-secondary)" }}>
              {toast.summary}
            </div>
          </div>
        )}
      </For>
    </div>
  );
}

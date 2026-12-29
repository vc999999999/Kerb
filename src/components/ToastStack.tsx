import { For } from "solid-js";
import {
  appStore,
  dismissToast,
  focusTaskCard,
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
              void focusTaskCard(toast.task_id);
            }}
          >
            <div class="toast-head">
              <span>{toast.kind === "quota" ? "Quota" : toast.kind === "permission" ? "Approval" : "Attention"}</span>
              <span style={{ color: "var(--text-muted)" }}>View →</span>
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

import { AlertTriangle, ArrowRight, Gauge, ShieldAlert } from "lucide-solid";
import { For, Match, Switch } from "solid-js";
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
              <span class="toast-kind">
                <Switch fallback={<AlertTriangle size={13} strokeWidth={2} aria-hidden="true" />}>
                  <Match when={toast.kind === "quota"}>
                    <Gauge size={13} strokeWidth={2} aria-hidden="true" />
                  </Match>
                  <Match when={toast.kind === "permission"}>
                    <ShieldAlert size={13} strokeWidth={2} aria-hidden="true" />
                  </Match>
                </Switch>
                <span>
                  {toast.kind === "quota"
                    ? "Quota"
                    : toast.kind === "permission"
                      ? "Approval"
                      : "Attention"}
                </span>
              </span>
              <span class="toast-cta">
                <span>View</span>
                <ArrowRight size={11.5} strokeWidth={2.2} aria-hidden="true" />
              </span>
            </div>
            <div class="toast-title">{toast.title}</div>
            <div class="toast-summary">{toast.summary}</div>
          </div>
        )}
      </For>
    </div>
  );
}

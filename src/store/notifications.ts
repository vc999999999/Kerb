import { produce } from "solid-js/store";
import type { ToastAlert } from "../types/protocol";
import { errorMessage } from "../utils/errors";
import { hasTaskCard } from "./selectors";
import { appStore, setAppStore } from "./state";

const toastTimers = new Map<string, number>();

function scheduleToastRemoval(toastId: string): void {
  const existing = toastTimers.get(toastId);
  if (existing !== undefined) {
    window.clearTimeout(existing);
  }
  const timer = window.setTimeout(() => {
    const found = appStore.toasts.find((t) => t.id === toastId);
    if (!found) {
      toastTimers.delete(toastId);
      return;
    }
    if (found.paused) {
      scheduleToastRemoval(toastId);
      return;
    }
    dismissToast(toastId);
  }, 6000);
  toastTimers.set(toastId, timer);
}

export function pushToast(alert: ToastAlert): void {
  // Some broadcasts have no task snapshot. Never promote an unknown or child
  // ID to a notification (and a clickable focus target) via the toast alone.
  const task = appStore.tasks.find((item) => item.id === alert.task_id);
  if (!task || !hasTaskCard(task) || task.muted) return;
  setAppStore(
    produce((draft) => {
      draft.toasts.push({ ...alert, paused: false });
      while (draft.toasts.length > 2) {
        const evicted = draft.toasts.shift();
        if (evicted) {
          const timer = toastTimers.get(evicted.id);
          if (timer !== undefined) {
            window.clearTimeout(timer);
            toastTimers.delete(evicted.id);
          }
        }
      }
    }),
  );
  scheduleToastRemoval(alert.id);
}

export function setToastPaused(toastId: string, paused: boolean): void {
  setAppStore("toasts", (t) => t.id === toastId, "paused", paused);
}

export function dismissToast(toastId: string): void {
  const timer = toastTimers.get(toastId);
  if (timer !== undefined) {
    window.clearTimeout(timer);
    toastTimers.delete(toastId);
  }
  setAppStore("toasts", (list) => list.filter((t) => t.id !== toastId));
}

export function showActionError(err: unknown): void {
  setAppStore("actionError", errorMessage(err));
}

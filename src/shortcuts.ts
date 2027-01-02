import {
  activePlanSession,
  allCapsules,
  appStore,
  cancelActivePlan,
  closeDiffDrawer,
  closeQuickDispatch,
  collapseExpandedCard,
  confirmActivePlan,
  cycleExpandedCard,
  confirmDiscardTask,
  confirmMergeAcceptanceTask,
  expandedCapsule,
  getUnresolvedDecision,
  MERGE_SECRET_MARKER,
  openDiffDrawer,
  openQuickDispatch,
  resolveDecision,
  retryFailedTask,
  setAppStore,
  showActionError,
  togglePlanEditing,
  toggleTheme,
  toggleWho,
} from "./store/appStore";
import type { Task } from "./types/protocol";
import { errorMessage } from "./utils/errors";

// Escape closes exactly one layer, starting with the most specific editor.
function dismissTopLayer(): void {
  if (appStore.draftCommentLine !== null) return setAppStore("draftCommentLine", null);
  if (appStore.discardConfirmTaskId !== null) {
    if (appStore.discardConfirmBusy) return;
    return setAppStore({ discardConfirmTaskId: null, discardForceArmed: false });
  }
  if (appStore.checkpointModalTaskId !== null) return setAppStore("checkpointModalTaskId", null);
  if (appStore.drawerTaskId !== null) return closeDiffDrawer();
  if (appStore.quickDispatchOpen) return closeQuickDispatch();
  if (appStore.settingsModalOpen) return setAppStore("settingsModalOpen", false);
  if (appStore.autopilotsModalOpen) return setAppStore("autopilotsModalOpen", false);
  if (appStore.dnaModalProjectId !== null) return setAppStore("dnaModalProjectId", null);
  if (appStore.repoModalOpen) return setAppStore("repoModalOpen", false);
  if (appStore.ambientPopover !== null) return setAppStore("ambientPopover", null);
  if (appStore.whoOpen) return setAppStore("whoOpen", false);
  if (expandedCapsule()?.kind === "plan" && activePlanSession()?.draft.editing) return togglePlanEditing();
  if (expandedCapsule()?.kind === "running") collapseExpandedCard();
}

function toggleDispatch(): void {
  if (appStore.quickDispatchOpen) closeQuickDispatch();
  else if (appStore.projects.length > 0 || appStore.mode === "demo") openQuickDispatch();
  else setAppStore("repoModalOpen", true);
}

function openDiscardConfirm(taskId: string): void {
  setAppStore({
    discardConfirmTaskId: taskId,
    discardForceArmed: false,
    discardConfirmBusy: false,
  });
}

function handlePlan(event: KeyboardEvent, key: string): void {
  switch (key) {
    case "y":
      event.preventDefault();
      void confirmActivePlan().catch(showActionError);
      break;
    case "e":
      event.preventDefault();
      togglePlanEditing();
      break;
    case "x":
      event.preventDefault();
      void cancelActivePlan();
  }
}

function handleAcceptance(event: KeyboardEvent, key: string, task: Task, onButton: boolean): void {
  if (key === "m") {
    event.preventDefault();
    void confirmMergeAcceptanceTask(task.id).catch((err) => {
      const msg = errorMessage(err);
      // A conflict raises its own decision card and a secret refusal is rendered inline by
      // the acceptance card, so neither needs a toast on top.
      if (!msg.includes("合并冲突") && !msg.includes(MERGE_SECRET_MARKER)) showActionError(err);
    });
  } else if ((key === "d" || (key === " " && !onButton)) && task.branch_name !== "local") {
    event.preventDefault();
    void openDiffDrawer(task.id);
  }
}

function handleDecision(event: KeyboardEvent, key: string, task: Task): void {
  const decision = getUnresolvedDecision(task.id);
  if (decision) {
    const action = decision.actions?.find((item) => item.key?.toLowerCase() === key);
    if (!action) return;
    event.preventDefault();
    void resolveDecision(task.id, decision.card_id, decision.kind, action.id, action.label);
  } else if (key === "y" && task.state === "failed") {
    event.preventDefault();
    void retryFailedTask(task.id);
  }
}

function handleDeck(event: KeyboardEvent, key: string, onButton: boolean): void {
  if (key === "t") {
    event.preventDefault();
    return toggleTheme();
  }
  if (["Tab", "ArrowDown", "ArrowUp"].includes(event.key) && allCapsules().length > 0) {
    event.preventDefault();
    const backwards = event.key === "ArrowUp" || (event.key === "Tab" && event.shiftKey);
    return cycleExpandedCard(backwards ? -1 : 1);
  }

  const card = expandedCapsule();
  if (!card) return;
  if (card.kind === "plan") return handlePlan(event, key);
  const { task } = card;
  if (key === "x") {
    event.preventDefault();
    openDiscardConfirm(task.id);
  } else if (key === "b") {
    if (appStore.taskDetails[task.id]?.checkpoints.length) {
      event.preventDefault();
      setAppStore("checkpointModalTaskId", task.id);
    }
  } else if (card.kind === "acceptance") {
    handleAcceptance(event, key, task, onButton);
  } else if (card.kind === "decision") {
    handleDecision(event, key, task);
  }
}

export function createShortcutHandler() {
  return (event: KeyboardEvent): void => {
    const key = event.key.toLowerCase();
    const command = event.metaKey || event.ctrlKey;
    if (command && (key === "n" || key === "k")) {
      event.preventDefault();
      return toggleDispatch();
    }
    if (!command && key === "w") {
      const active = document.activeElement as HTMLElement | null;
      const tag = active?.tagName.toUpperCase() ?? "";
      if (!["INPUT", "TEXTAREA", "SELECT"].includes(tag) && !active?.isContentEditable) {
        event.preventDefault();
        return toggleWho();
      }
    }
    if (event.key === "Escape") return dismissTopLayer();

    const discardId = appStore.discardConfirmTaskId;
    if (discardId !== null) {
      if (key === "x" || event.key === "Enter") {
        event.preventDefault();
        void confirmDiscardTask();
      }
      return;
    }

    const active = document.activeElement as HTMLElement | null;
    const tag = active?.tagName.toUpperCase() ?? "";
    if (
      command ||
      event.altKey ||
      active?.isContentEditable ||
      ["INPUT", "TEXTAREA", "SELECT"].includes(tag)
    )
      return;

    if (appStore.drawerTaskId !== null) {
      if (appStore.draftCommentLine === null && (key === " " || key === "d")) {
        event.preventDefault();
        closeDiffDrawer();
      }
      return;
    }
    if (
      appStore.quickDispatchOpen ||
      appStore.whoOpen ||
      appStore.checkpointModalTaskId !== null ||
      appStore.settingsModalOpen ||
      appStore.autopilotsModalOpen ||
      appStore.dnaModalProjectId !== null ||
      appStore.repoModalOpen
    )
      return;

    handleDeck(event, key, tag === "BUTTON" || active?.getAttribute("role") === "button");
  };
}

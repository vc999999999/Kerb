import {
  allCapsules,
  appStore,
  cancelActivePlan,
  closeDiffDrawer,
  closeQuickDispatch,
  collapseExpandedCard,
  confirmActivePlan,
  cycleExpandedCard,
  deleteTaskConversation,
  expandedCapsule,
  getUnresolvedDecision,
  mergeAcceptanceTask,
  openDiffDrawer,
  openQuickDispatch,
  resolveDecision,
  retryFailedTask,
  setAppStore,
  showActionError,
  togglePlanEditing,
  toggleTheme,
} from "./store/appStore";
import type { Task } from "./types/protocol";
import { errorMessage } from "./utils/errors";

interface ModalControls {
  autopilotsOpen: () => boolean;
  closeAutopilots: () => void;
  dnaOpen: () => boolean;
  closeDna: () => void;
}

// Escape closes exactly one layer, starting with the most specific editor.
function dismissTopLayer(modals: ModalControls): void {
  if (appStore.draftCommentLine !== null) return setAppStore("draftCommentLine", null);
  if (appStore.discardConfirmTaskId !== null) return setAppStore("discardConfirmTaskId", null);
  if (appStore.checkpointModalTaskId !== null) return setAppStore("checkpointModalTaskId", null);
  if (appStore.drawerTaskId !== null) return closeDiffDrawer();
  if (appStore.quickDispatchOpen) return closeQuickDispatch();
  if (appStore.settingsModalOpen) return setAppStore("settingsModalOpen", false);
  if (modals.autopilotsOpen()) return modals.closeAutopilots();
  if (modals.dnaOpen()) return modals.closeDna();
  if (appStore.repoModalOpen) return setAppStore("repoModalOpen", false);
  if (appStore.ambientPopover !== null) return setAppStore("ambientPopover", null);
  if (expandedCapsule()?.kind === "plan" && appStore.planDraft?.editing) return togglePlanEditing();
  if (appStore.expandedCardId !== null) collapseExpandedCard();
}

function toggleDispatch(): void {
  if (appStore.quickDispatchOpen) closeQuickDispatch();
  else if (appStore.projects.length > 0 || appStore.mode === "demo") openQuickDispatch();
  else setAppStore("repoModalOpen", true);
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
    void mergeAcceptanceTask(task.id).catch((err) => {
      if (!errorMessage(err).includes("合并冲突")) showActionError(err);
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
    setAppStore("discardConfirmTaskId", task.id);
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

export function createShortcutHandler(modals: ModalControls) {
  return (event: KeyboardEvent): void => {
    const key = event.key.toLowerCase();
    const command = event.metaKey || event.ctrlKey;
    if (command && (key === "n" || key === "k")) {
      event.preventDefault();
      return toggleDispatch();
    }
    if (event.key === "Escape") return dismissTopLayer(modals);

    const discardId = appStore.discardConfirmTaskId;
    if (discardId !== null) {
      if (key === "x" || event.key === "Enter") {
        event.preventDefault();
        setAppStore("discardConfirmTaskId", null);
        void deleteTaskConversation(discardId);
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
      appStore.checkpointModalTaskId !== null ||
      appStore.settingsModalOpen ||
      modals.autopilotsOpen() ||
      appStore.repoModalOpen
    )
      return;

    handleDeck(event, key, tag === "BUTTON" || active?.getAttribute("role") === "button");
  };
}

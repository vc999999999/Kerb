import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { produce } from "solid-js/store";
import { kerbApi } from "./api/kerb";
import { AmbientPill } from "./components/AmbientPill";
import { AutopilotsModal } from "./components/AutopilotsModal";
import { HarnessDnaModal } from "./components/HarnessDnaModal";
import { onOpenHarnessDna } from "./api/harness";
import { t } from "./i18n";
import { CheckpointModal } from "./components/CheckpointModal";
import { DiffDrawer } from "./components/DiffDrawer";
import { DiscardConfirmModal } from "./components/DiscardConfirmModal";
import { FocusDeck } from "./components/FocusDeck";
import { QuickDispatchModal } from "./components/QuickDispatchModal";
import { RepoConfigModal } from "./components/RepoConfigModal";
import { SettingsModal } from "./components/SettingsModal";
import { ToastStack } from "./components/ToastStack";
import {
  allCapsules,
  applyEnvelope,
  appStore,
  bootstrapApp,
  cancelActivePlan,
  closeDiffDrawer,
  closeQuickDispatch,
  collapseExpandedCard,
  confirmActivePlan,
  cycleExpandedCard,
  deleteTaskConversation,
  expandedCapsule,
  focusTaskCard,
  getUnresolvedDecision,
  mergeAcceptanceTask,
  openDiffDrawer,
  openQuickDispatch,
  resolveDecision,
  retryFailedTask,
  setAppStore,
  showActionError,
  toggleTheme,
} from "./store/appStore";

export function App() {
  const [autopilotsOpen, setAutopilotsOpen] = createSignal(false);
  const [dnaProjectId, setDnaProjectId] = createSignal<string | null>(null);

  onMount(() => {
    void bootstrapApp();

    const offOpenDna = onOpenHarnessDna((pid) => setDnaProjectId(pid));

    let unlisten: (() => void) | undefined;
    let unlistenFocus: (() => void) | undefined;
    void kerbApi
      .onHarnessEvent((env) => applyEnvelope(env))
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {
        // Running outside Tauri shell (e.g. plain Vite preview)
      });
    void kerbApi
      .onFocusTask((taskId) => {
        void focusTaskCard(taskId);
      })
      .then((fn) => {
        unlistenFocus = fn;
      })
      .catch(() => {});

    const onKeyDown = (e: KeyboardEvent) => {
      const activeEl = document.activeElement as HTMLElement | null;
      const tag = (activeEl?.tagName ?? "").toUpperCase();
      const inInput =
        tag === "INPUT" ||
        tag === "TEXTAREA" ||
        tag === "SELECT" ||
        Boolean(activeEl?.isContentEditable);

      // ⌘N / ⌘K — Quick Dispatch Modal
      if (
        (e.metaKey || e.ctrlKey) &&
        (e.key.toLowerCase() === "n" || e.key.toLowerCase() === "k")
      ) {
        e.preventDefault();
        if (appStore.quickDispatchOpen) {
          closeQuickDispatch();
        } else if (appStore.projects.length > 0 || appStore.mode === "demo") {
          openQuickDispatch();
        } else {
          setAppStore("repoModalOpen", true);
        }
        return;
      }

      // Layered Esc dismissal
      if (e.key === "Escape") {
        if (appStore.draftCommentLine !== null) {
          setAppStore("draftCommentLine", null);
          return;
        }
        if (appStore.discardConfirmTaskId !== null) {
          setAppStore("discardConfirmTaskId", null);
          return;
        }
        if (appStore.checkpointModalTaskId !== null) {
          setAppStore("checkpointModalTaskId", null);
          return;
        }
        if (appStore.drawerTaskId !== null) {
          closeDiffDrawer();
          return;
        }
        if (appStore.quickDispatchOpen) {
          closeQuickDispatch();
          return;
        }
        if (appStore.settingsModalOpen) {
          setAppStore("settingsModalOpen", false);
          return;
        }
        if (autopilotsOpen()) {
          setAutopilotsOpen(false);
          return;
        }
        if (dnaProjectId() !== null) {
          setDnaProjectId(null);
          return;
        }
        if (appStore.repoModalOpen) {
          setAppStore("repoModalOpen", false);
          return;
        }
        if (appStore.ambientPopover !== null) {
          setAppStore("ambientPopover", null);
          return;
        }
        const open = expandedCapsule();
        if (open?.kind === "plan" && appStore.planDraft?.editing) {
          setAppStore(
            produce((st) => {
              if (st.planDraft) st.planDraft.editing = false;
            }),
          );
          return;
        }
        if (appStore.expandedCardId !== null) {
          collapseExpandedCard();
          return;
        }
        return;
      }

      // Discard confirmation shortcuts (X / Enter)
      if (appStore.discardConfirmTaskId !== null) {
        const key = e.key.toLowerCase();
        if (key === "x" || e.key === "Enter") {
          e.preventDefault();
          const tid = appStore.discardConfirmTaskId;
          setAppStore("discardConfirmTaskId", null);
          void deleteTaskConversation(tid);
        }
        return;
      }

      // Diff Drawer open shortcuts (Space / D to close when not typing)
      if (appStore.drawerTaskId !== null) {
        if (
          !inInput &&
          !e.metaKey &&
          !e.ctrlKey &&
          !e.altKey &&
          appStore.draftCommentLine === null
        ) {
          if (e.key === " " || e.key.toLowerCase() === "d") {
            e.preventDefault();
            closeDiffDrawer();
          }
        }
        return;
      }

      if (
        e.metaKey ||
        e.ctrlKey ||
        e.altKey ||
        inInput ||
        appStore.quickDispatchOpen ||
        appStore.checkpointModalTaskId !== null ||
        appStore.settingsModalOpen ||
        autopilotsOpen() ||
        appStore.repoModalOpen
      ) {
        return;
      }

      const key = e.key.toLowerCase();

      // Theme toggle
      if (key === "t") {
        e.preventDefault();
        toggleTheme();
        return;
      }

      // Accordion cycling across three-state capsules
      if (allCapsules().length > 0) {
        if (e.key === "Tab") {
          e.preventDefault();
          cycleExpandedCard(e.shiftKey ? -1 : 1);
          return;
        }
        if (e.key === "ArrowDown") {
          e.preventDefault();
          cycleExpandedCard(1);
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          cycleExpandedCard(-1);
          return;
        }
      }

      // Single-key actions apply only to the currently expanded capsule
      const active = expandedCapsule();
      if (!active) return;

      // P1 Plan Gate shortcuts
      if (active.kind === "plan") {
        if (key === "y") {
          e.preventDefault();
          void confirmActivePlan().catch(showActionError);
          return;
        }
        if (key === "e") {
          e.preventDefault();
          setAppStore(
            produce((st) => {
              if (st.planDraft) st.planDraft.editing = !st.planDraft.editing;
            }),
          );
          return;
        }
        if (key === "x") {
          e.preventDefault();
          void cancelActivePlan();
        }
        return;
      }

      const task = active.task;
      if (key === "x") {
        e.preventDefault();
        setAppStore("discardConfirmTaskId", task.id);
        return;
      }
      if (key === "b") {
        const cps = appStore.taskDetails[task.id]?.checkpoints ?? [];
        if (cps.length > 0) {
          e.preventDefault();
          setAppStore("checkpointModalTaskId", task.id);
        }
        return;
      }

      // Ready (Acceptance) shortcuts
      if (active.kind === "acceptance") {
        if (key === "m") {
          e.preventDefault();
          void mergeAcceptanceTask(task.id).catch((err) => {
            const msg = err instanceof Error ? err.message : String(err);
            if (!msg.includes("合并冲突")) showActionError(err);
          });
          return;
        }
        if (
          (key === "d" || (e.key === " " && tag !== "BUTTON" && activeEl?.getAttribute("role") !== "button")) &&
          task.branch_name !== "local"
        ) {
          e.preventDefault();
          void openDiffDrawer(task.id, 0);
          return;
        }
        return;
      }

      // Decision shortcuts
      if (active.kind === "decision") {
        const dec = getUnresolvedDecision(task.id);
        if (dec) {
          const match = (dec.actions ?? []).find(
            (a) => a.key && a.key.toLowerCase() === key,
          );
          if (match) {
            e.preventDefault();
            void resolveDecision(task.id, dec.card_id, dec.kind, match.id, match.label);
          }
          return;
        }
        if (key === "y" && task.state === "failed") {
          e.preventDefault();
          void retryFailedTask(task.id);
        }
      }
    };

    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => {
      document.removeEventListener("keydown", onKeyDown);
      offOpenDna();
      unlisten?.();
      unlistenFocus?.();
    });
  });

  return (
    <Show
      when={!appStore.loading}
      fallback={<div class="loading-screen">{t("Loading Kerb…", "正在加载 Kerb…")}</div>}
    >
      <Show
        when={!appStore.error}
        fallback={
          <div class="loading-screen" style={{ color: "var(--sig-blocked)" }}>
            {t("Startup failed:", "启动失败：")} {appStore.error}
          </div>
        }
      >
        <div class="app blackbox-shell">
          <AmbientPill onOpenAutopilots={() => setAutopilotsOpen(true)} />
          <FocusDeck />
          <QuickDispatchModal />
          <DiffDrawer />
          <CheckpointModal />
          <DiscardConfirmModal />
          <HarnessDnaModal
            projectId={dnaProjectId()}
            onClose={() => setDnaProjectId(null)}
          />
          <Show when={appStore.mode === "live"}>
            <RepoConfigModal />
            <SettingsModal />
            <AutopilotsModal
              open={autopilotsOpen()}
              onClose={() => setAutopilotsOpen(false)}
            />
          </Show>
          <Show when={appStore.actionError}>
            <div class="action-error" role="alert">
              <span>{appStore.actionError}</span>
              <button
                type="button"
                class="btn ghost sm"
                onClick={() => setAppStore("actionError", null)}
              >
                {t("Close", "关闭")}
              </button>
            </div>
          </Show>
          <ToastStack />
        </div>
      </Show>
    </Show>
  );
}

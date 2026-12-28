import { onCleanup, onMount, Show } from "solid-js";
import { kerbApi } from "./api/kerb";
import { CommandPalette } from "./components/CommandPalette";
import { DiffDrawer } from "./components/DiffDrawer";
import { MainCanvas } from "./components/MainCanvas";
import { MergeSafetyModal } from "./components/MergeSafetyModal";
import { RepoConfigModal } from "./components/RepoConfigModal";
import { SettingsModal } from "./components/SettingsModal";
import { Sidebar } from "./components/Sidebar";
import { ToastStack } from "./components/ToastStack";
import { TopBar } from "./components/TopBar";
import {
  ackActiveIfFocused,
  applyEnvelope,
  appStore,
  bootstrapApp,
  closeDiffDrawer,
  closeMergeModal,
  openDiffDrawer,
  openMergeModal,
  resolveDecision,
  scopedTasks,
  selectCoordinator,
  selectTask,
  setAppStore,
  toggleTheme,
  visibleTasks,
} from "./store/appStore";
import type { DecisionRequiredPayload } from "./types/protocol";

export function App() {
  onMount(() => {
    void bootstrapApp();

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
        void selectTask(taskId, true);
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

      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setAppStore("paletteOpen", (v) => !v);
        return;
      }

      if (e.key === "Escape") {
        if (appStore.draftCommentLine !== null) {
          setAppStore("draftCommentLine", null);
          return;
        }
        if (appStore.settingsModalOpen) {
          setAppStore("settingsModalOpen", false);
          return;
        }
        if (appStore.repoModalOpen) {
          setAppStore("repoModalOpen", false);
          return;
        }
        if (appStore.paletteOpen) {
          setAppStore("paletteOpen", false);
          return;
        }
        if (appStore.mergeModalTaskId !== null) {
          closeMergeModal();
          return;
        }
        if (appStore.drawerTaskId !== null) {
          closeDiffDrawer();
          return;
        }
        return;
      }

      if (
        e.metaKey ||
        e.ctrlKey ||
        e.altKey ||
        inInput ||
        appStore.paletteOpen ||
        appStore.settingsModalOpen ||
        appStore.repoModalOpen ||
        appStore.mergeModalTaskId !== null
      ) {
        return;
      }

      const key = e.key.toLowerCase();
      if (appStore.drawerTaskId !== null) {
        if (key === "d" && appStore.draftCommentLine === null) {
          e.preventDefault();
          closeDiffDrawer();
        }
        return;
      }
      if (key === "t") {
        toggleTheme();
        return;
      }
      if (key === "0") {
        selectCoordinator();
        return;
      }
      if (key === "1") {
        const first = scopedTasks().find(
          (t) => t.state === "blocked" || t.state === "failed",
        );
        if (first) void selectTask(first.id);
        return;
      }
      if (key === "2") {
        const first = scopedTasks().find(
          (t) =>
            t.state === "running" ||
            t.state === "queued" ||
            t.state === "reviewing",
        );
        if (first) void selectTask(first.id);
        return;
      }
      if (key === "3") {
        const first = scopedTasks().find((t) => t.state === "done");
        if (first) void selectTask(first.id);
        return;
      }

      if (key === "j" || key === "k") {
        const list = visibleTasks();
        if (list.length === 0) return;
        const curIdx = list.findIndex((t) => t.id === appStore.activeId);
        const nextIdx =
          key === "j"
            ? (curIdx + 1) % list.length
            : (curIdx - 1 + list.length) % list.length;
        void selectTask(list[nextIdx].id);
        return;
      }

      const cur = appStore.tasks.find((t) => t.id === appStore.activeId);
      if (!cur) return;

      if (key === "d") {
        e.preventDefault();
        void openDiffDrawer(cur.id, 0);
        return;
      }

      if (key === "m" && cur.state === "done") {
        openMergeModal(cur.id);
        return;
      }

      // Active decision card quick keys: Y / E / N
      const detail = appStore.taskDetails[cur.id];
      if (!detail) return;
      const resolvedIds = new Set<string>();
      for (const ev of detail.events) {
        if (ev.kind === "decision_resolved" && typeof ev.payload.card_id === "string") {
          resolvedIds.add(ev.payload.card_id);
        }
      }
      for (let i = detail.events.length - 1; i >= 0; i--) {
        const ev = detail.events[i];
        if (ev.kind !== "decision_required" && ev.kind !== "error") continue;
        const p = ev.payload as unknown as DecisionRequiredPayload;
        if (!p?.card_id || resolvedIds.has(p.card_id)) continue;
        const match = (p.actions ?? []).find(
          (a) => a.key && a.key.toLowerCase() === key,
        );
        if (match) {
          void resolveDecision(cur.id, p.card_id, p.kind, match.id, match.label);
        }
        break;
      }
    };

    const onFocus = () => {
      void ackActiveIfFocused();
    };
    window.addEventListener("focus", onFocus);
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => {
      window.removeEventListener("focus", onFocus);
      document.removeEventListener("keydown", onKeyDown);
      unlisten?.();
      unlistenFocus?.();
    });
  });

  return (
    <Show
      when={!appStore.loading}
      fallback={<div class="loading-screen">KERB // INITIALIZING SQLITE EVENT STORE...</div>}
    >
      <Show
        when={!appStore.error}
        fallback={
          <div class="loading-screen" style={{ color: "var(--sig-blocked)" }}>
            KERB // BOOT ERROR: {appStore.error}
          </div>
        }
      >
        <div class="app">
          <TopBar />
          <div class="workspace">
            <Sidebar />
            <MainCanvas />
          </div>
          <DiffDrawer />
          <CommandPalette />
          <RepoConfigModal />
          <SettingsModal />
          <MergeSafetyModal />
          <ToastStack />
        </div>
      </Show>
    </Show>
  );
}

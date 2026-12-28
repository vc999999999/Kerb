import { onCleanup, onMount, Show } from "solid-js";
import { kerbApi } from "./api/kerb";
import { CommandPalette } from "./components/CommandPalette";
import { DiffDrawer } from "./components/DiffDrawer";
import { MainCanvas } from "./components/MainCanvas";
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
  confirmMergeTask,
  openDiffDrawer,
  openNewConversation,
  resolveDecision,
  scopedTasks,
  selectTask,
  setAppStore,
  showActionError,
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

      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "n") {
        if (appStore.projects.length > 0) {
          e.preventDefault();
          openNewConversation();
        }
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
        appStore.repoModalOpen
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

      // Resolve active decision card via Y/E/N (works on active thread OR front card on Home Ask Deck)
      const cur =
        appStore.tasks.find((t) => t.id === appStore.activeId) ??
        scopedTasks().find((t) => t.state === "blocked" || t.state === "failed");

      if (appStore.activeId && cur) {
        if (key === "d") {
          e.preventDefault();
          void openDiffDrawer(cur.id, 0);
          return;
        }
        if (key === "m" && cur.state === "done") {
          e.preventDefault();
          void confirmMergeTask(cur.id).catch((err) => {
            const msg = err instanceof Error ? err.message : String(err);
            if (!msg.includes("合并冲突")) showActionError(err);
          });
          return;
        }
      }

      if (!cur) return;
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
      fallback={<div class="loading-screen">正在加载 Kerb...</div>}
    >
      <Show
        when={!appStore.error}
        fallback={
          <div class="loading-screen" style={{ color: "var(--sig-blocked)" }}>
            启动失败：{appStore.error}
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
          <Show when={appStore.mode === "live"}>
            <RepoConfigModal />
            <SettingsModal />
          </Show>
          <Show when={appStore.actionError}>
            <div class="action-error" role="alert">
              <span>{appStore.actionError}</span>
              <button
                class="btn ghost sm"
                onClick={() => setAppStore("actionError", null)}
              >
                关闭
              </button>
            </div>
          </Show>
          <ToastStack />
        </div>
      </Show>
    </Show>
  );
}

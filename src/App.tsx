import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { createShortcutHandler } from "./shortcuts";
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
import { applyEnvelope, appStore, bootstrapApp, focusTaskCard, setAppStore } from "./store/appStore";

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

    const onKeyDown = createShortcutHandler({
      autopilotsOpen,
      closeAutopilots: () => setAutopilotsOpen(false),
      dnaOpen: () => dnaProjectId() !== null,
      closeDna: () => setDnaProjectId(null),
    });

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

import { onCleanup, onMount, Show } from "solid-js";
import { createShortcutHandler } from "./shortcuts";
import { kerbApi } from "./api/kerb";
import { AmbientPill } from "./components/AmbientPill";
import { AutopilotsModal } from "./components/AutopilotsModal";
import { HarnessDnaModal } from "./components/HarnessDnaModal";
import { t } from "./i18n";
import { CheckpointModal } from "./components/CheckpointModal";
import { DiffDrawer } from "./components/DiffDrawer";
import { DiscardConfirmModal } from "./components/DiscardConfirmModal";
import { FocusDeck } from "./components/FocusDeck";
import { QuickDispatchModal } from "./components/QuickDispatchModal";
import { RepoConfigModal } from "./components/RepoConfigModal";
import { SettingsModal } from "./components/SettingsModal";
import { ToastStack } from "./components/ToastStack";
import { applyEnvelope, appStore, bootstrapApp, setAppStore } from "./store/appStore";

export function App() {
  onMount(() => {
    void bootstrapApp();

    let unlisten: (() => void) | undefined;
    void kerbApi
      .onHarnessEvent((env) => applyEnvelope(env))
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {
        // Running outside Tauri shell (e.g. plain Vite preview)
      });

    const onKeyDown = createShortcutHandler();
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => {
      document.removeEventListener("keydown", onKeyDown);
      unlisten?.();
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
          <AmbientPill />
          <FocusDeck />
          <QuickDispatchModal />
          <DiffDrawer />
          <CheckpointModal />
          <DiscardConfirmModal />
          <HarnessDnaModal
            projectId={appStore.dnaModalProjectId}
            onClose={() => setAppStore("dnaModalProjectId", null)}
          />
          <Show when={appStore.mode === "live"}>
            <RepoConfigModal />
            <SettingsModal />
            <AutopilotsModal
              open={appStore.autopilotsModalOpen}
              onClose={() => setAppStore("autopilotsModalOpen", false)}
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

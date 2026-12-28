import { For, Show } from "solid-js";
import {
  appStore,
  isProjectLive,
  openNewConversation,
  projectAttentionCount,
  setActiveProject,
  setAppStore,
  simulateAlert,
  totalAttentionCount,
} from "../store/appStore";

export function TopBar() {
  return (
    <header class="topbar" style={{ height: "44px" }}>
      <div class="topbar-left">
        <span
          class="brand"
          onClick={() => openNewConversation()}
          title="返回主对话 (⌘N)"
        >
          <span class="brand-mark" />
          <span>Kerb</span>
          <Show when={appStore.mode === "demo"}>
            <span class="mode-chip">演示</span>
          </Show>
        </span>

        <div class="project-strip" role="tablist" aria-label="仓库筛选">
          <Show when={appStore.projects.length > 1}>
            <button
              class={`proj-chip ${appStore.activeProjectId === "all" ? "active" : ""}`}
              onClick={() => setActiveProject("all")}
            >
              <span>全部</span>
              <Show when={totalAttentionCount() > 0}>
                <span class="proj-alert-badge">{totalAttentionCount()}</span>
              </Show>
            </button>
          </Show>

          <For each={appStore.projects}>
            {(proj) => {
              const live = () => isProjectLive(proj.id);
              const alerts = () => projectAttentionCount(proj.id);
              return (
                <button
                  class={`proj-chip ${appStore.activeProjectId === proj.id || appStore.projects.length === 1 ? "active" : ""}`}
                  onClick={() => setActiveProject(proj.id)}
                  title={proj.repo_path}
                >
                  <span class={`proj-dot ${live() ? "live" : ""}`} />
                  <span>{proj.name}</span>
                  <Show when={alerts() > 0}>
                    <span class="proj-alert-badge">{alerts()}</span>
                  </Show>
                </button>
              );
            }}
          </For>

          <Show when={appStore.mode === "live" && appStore.projects.length === 0}>
            <button
              class="proj-chip add-btn"
              onClick={() => setAppStore("repoModalOpen", true)}
            >
              + 仓库
            </button>
          </Show>
        </div>
      </div>

      <div class="topbar-right">
        <Show when={appStore.mode === "demo"}>
          <button
            class="btn ghost sm"
            onClick={() => void simulateAlert("blocked_quota")}
            title="触发一条模拟告警用于预览 Toast"
          >
            模拟告警
          </button>
        </Show>

        <button
          class="btn ghost sm"
          onClick={() => setAppStore("paletteOpen", true)}
          title="命令面板 (⌘K)"
        >
          <span class="kbd">⌘K</span>
        </button>

        <Show when={appStore.mode === "live"}>
          <button
            class="btn ghost sm"
            onClick={() => setAppStore("settingsModalOpen", true)}
            title="设置与维护"
          >
            设置
          </button>
        </Show>
      </div>
    </header>
  );
}

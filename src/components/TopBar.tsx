import { For, Show } from "solid-js";
import {
  appStore,
  effectiveProjectAdapter,
  isProjectLive,
  projectAttentionCount,
  setActiveProject,
  setAppStore,
  simulateAlert,
  toggleTheme,
  totalAttentionCount,
  visibleTasks,
} from "../store/appStore";
import { formatGB } from "../types/protocol";

export function TopBar() {
  const totalBytes = () =>
    visibleTasks().reduce((sum, t) => sum + t.disk_usage_bytes, 0);
  const totalLimit = () =>
    visibleTasks().reduce((sum, t) => sum + t.quota_disk_limit_bytes, 0) || 1;
  const pct = () => Math.min(100, Math.round((totalBytes() / totalLimit()) * 100));
  const fillClass = () => (pct() >= 90 ? "danger" : pct() >= 60 ? "warn" : "");

  return (
    <header class="topbar">
      <div class="topbar-left">
        <span class="brand">KERB // 0.1</span>
        <div class="project-strip" role="tablist" aria-label="项目筛选">
          <button
            class={`proj-chip ${appStore.activeProjectId === "all" ? "active" : ""}`}
            onClick={() => setActiveProject("all")}
            title="跨项目聚合视图（显示所有项目的任务与焦点）"
          >
            <span>ALL</span>
            <span style={{ opacity: "0.65" }}>({appStore.projects.length})</span>
            <Show when={totalAttentionCount() > 0}>
              <span class="proj-alert-badge">{totalAttentionCount()}</span>
            </Show>
          </button>

          <For each={appStore.projects}>
            {(proj) => {
              const live = () => isProjectLive(proj.id);
              const adapterTag = () => effectiveProjectAdapter(proj.id).toUpperCase();
              const alerts = () => projectAttentionCount(proj.id);
              return (
                <button
                  class={`proj-chip ${appStore.activeProjectId === proj.id ? "active" : ""}`}
                  onClick={() => setActiveProject(proj.id)}
                  title={`${proj.name} (${proj.default_branch}) · ${proj.repo_path} · ${live() ? `LIVE ${adapterTag()}` : "DEMO"}`}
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

          <button
            class="proj-chip add-btn"
            onClick={() => setAppStore("repoModalOpen", true)}
            title="添加或管理本地 Git 仓库"
          >
            + 项目
          </button>
        </div>
      </div>

      <div class="topbar-right">
        <div
          class="quota-mini"
          title={
            appStore.activeProjectId === "all"
              ? "全部项目活跃 Worktree 总占盘"
              : "当前项目活跃 Worktree 总占盘"
          }
        >
          <span>DISK</span>
          <div class="quota-bar">
            <div class={`quota-fill ${fillClass()}`} style={{ width: `${pct()}%` }} />
          </div>
          <span>{formatGB(totalBytes())}</span>
        </div>
        <button
          class="btn ghost"
          onClick={() => void simulateAlert("blocked_quota")}
          title="向 SQLite 写入一条模拟 BLOCKED 事件并测试低噪 Toast"
        >
          模拟告警
        </button>
        <button class="btn ghost" onClick={toggleTheme} title="快捷键 T">
          {appStore.theme === "carbon" ? "PAPER" : "CARBON"} <span class="kbd">T</span>
        </button>
        <button class="btn" onClick={() => setAppStore("paletteOpen", true)}>
          命令面板 <span class="kbd">⌘K</span>
        </button>
      </div>
    </header>
  );
}

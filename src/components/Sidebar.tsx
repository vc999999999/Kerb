import { For, Show } from "solid-js";
import {
  activeProject,
  appStore,
  projectName,
  scopedTasks,
  selectCoordinator,
  selectTask,
  setAppStore,
} from "../store/appStore";
import { formatMB, type Task } from "../types/protocol";

export function Sidebar() {
  const showProjectTag = () =>
    appStore.activeProjectId === "all" && appStore.projects.length > 1;

  const needDecision = () =>
    scopedTasks().filter((t) => t.state === "blocked" || t.state === "failed");
  const running = () =>
    scopedTasks().filter(
      (t) =>
        t.state === "queued" || t.state === "running" || t.state === "reviewing",
    );
  const readyAccept = () => scopedTasks().filter((t) => t.state === "done");
  const archived = () =>
    scopedTasks().filter((t) => t.state === "merged" || t.state === "archived");

  const decisionPillClass = (t: Task) => {
    if (t.blocked_kind === "quota") return "quota";
    if (t.state === "failed") return "failed";
    return t.blocked_kind ?? "blocked";
  };

  const decisionPillText = (t: Task) => t.blocked_kind ?? t.state;

  return (
    <aside class="sidebar">
      <div class="sidebar-scroll">
        {/* 01 // NEED DECISION */}
        <div class="group-header alert">
          <span>01 // NEED DECISION</span>
          <span class="group-count">{needDecision().length}</span>
        </div>
        <Show
          when={needDecision().length > 0}
          fallback={<div class="group-empty">暂无阻塞或报错任务</div>}
        >
          <For each={needDecision()}>
            {(task) => (
              <div
                class={`task-item ${appStore.activeId === task.id ? "active" : ""} ${task.unread_alert ? "unread" : ""}`}
                onClick={() => void selectTask(task.id)}
              >
                <div class="task-row-top">
                  <span class="task-title">
                    {task.unread_alert ? "● " : ""}
                    {task.title}
                  </span>
                  <span class={`pill ${decisionPillClass(task)}`}>
                    {decisionPillText(task)}
                  </span>
                </div>
                <div class="task-meta">
                  <span
                    style={{
                      display: "inline-flex",
                      "align-items": "center",
                      overflow: "hidden",
                      "text-overflow": "ellipsis",
                      "white-space": "nowrap",
                    }}
                  >
                    <Show when={showProjectTag()}>
                      <span class="proj-tag">{projectName(task.project_id)}</span>
                    </Show>
                    {task.muted ? "[MUTED] " : ""}
                    {task.stage}
                  </span>
                  <span>{formatMB(task.disk_usage_bytes)}</span>
                </div>
              </div>
            )}
          </For>
        </Show>

        {/* 02 // RUNNING (MUTED) */}
        <div
          class="group-header"
          onClick={() => setAppStore("runningCollapsed", (v) => !v)}
        >
          <span>
            {appStore.runningCollapsed ? "▶" : "▼"} 02 // RUNNING (MUTED)
          </span>
          <span class="group-count">{running().length}</span>
        </div>
        <Show when={!appStore.runningCollapsed}>
          <Show
            when={running().length > 0}
            fallback={<div class="group-empty">无后台运行任务</div>}
          >
            <For each={running()}>
              {(task) => (
                <div
                  class={`task-item ${appStore.activeId === task.id ? "active" : ""}`}
                  onClick={() => void selectTask(task.id)}
                >
                  <div class="task-row-top">
                    <span class="task-title muted-text">{task.title}</span>
                    <span class={`pill ${task.state}`}>{task.state}</span>
                  </div>
                  <div class="task-meta">
                    <span
                      style={{
                        display: "inline-flex",
                        "align-items": "center",
                        overflow: "hidden",
                        "text-overflow": "ellipsis",
                        "white-space": "nowrap",
                      }}
                    >
                      <Show when={showProjectTag()}>
                        <span class="proj-tag">{projectName(task.project_id)}</span>
                      </Show>
                      {task.stage}
                    </span>
                    <span>{formatMB(task.disk_usage_bytes)}</span>
                  </div>
                </div>
              )}
            </For>
          </Show>
        </Show>

        {/* 03 // READY TO ACCEPT */}
        <div class="group-header accept">
          <span>03 // READY TO ACCEPT</span>
          <span class="group-count">{readyAccept().length}</span>
        </div>
        <Show
          when={readyAccept().length > 0}
          fallback={<div class="group-empty">暂无待验收任务</div>}
        >
          <For each={readyAccept()}>
            {(task) => (
              <div
                class={`task-item done-item ${appStore.activeId === task.id ? "active" : ""}`}
                onClick={() => void selectTask(task.id)}
              >
                <div class="task-row-top">
                  <span class="task-title">{task.title}</span>
                  <span class={`pill done`}>DONE</span>
                </div>
                <div class="task-meta">
                  <span
                    style={{
                      display: "inline-flex",
                      "align-items": "center",
                      overflow: "hidden",
                      "text-overflow": "ellipsis",
                      "white-space": "nowrap",
                    }}
                  >
                    <Show when={showProjectTag()}>
                      <span class="proj-tag">{projectName(task.project_id)}</span>
                    </Show>
                    {task.stage}
                  </span>
                  <span>{formatMB(task.disk_usage_bytes)}</span>
                </div>
              </div>
            )}
          </For>
        </Show>

        {/* 04 // ARCHIVE (Collapsed by default) */}
        <Show when={archived().length > 0}>
          <div
            class="group-header"
            onClick={() => setAppStore("archiveCollapsed", (v) => !v)}
          >
            <span>
              {appStore.archiveCollapsed ? "▶" : "▼"} 04 // ARCHIVE
            </span>
            <span class="group-count">{archived().length}</span>
          </div>
          <Show when={!appStore.archiveCollapsed}>
            <For each={archived()}>
              {(task) => (
                <div
                  class={`task-item ${appStore.activeId === task.id ? "active" : ""}`}
                  onClick={() => void selectTask(task.id)}
                >
                  <div class="task-row-top">
                    <span class="task-title muted-text">{task.title}</span>
                    <span class="pill running">{task.state}</span>
                  </div>
                  <div class="task-meta">
                    <span
                      style={{
                        display: "inline-flex",
                        "align-items": "center",
                        overflow: "hidden",
                        "text-overflow": "ellipsis",
                        "white-space": "nowrap",
                      }}
                    >
                      <Show when={showProjectTag()}>
                        <span class="proj-tag">{projectName(task.project_id)}</span>
                      </Show>
                      {task.stage}
                    </span>
                    <span>{formatMB(task.disk_usage_bytes)}</span>
                  </div>
                </div>
              )}
            </For>
          </Show>
        </Show>
      </div>

      <div class="sidebar-footer">
        <button
          class={`coord-btn ${appStore.activeId === "coordinator" ? "active" : ""}`}
          onClick={selectCoordinator}
        >
          <div>
            <div class="mono" style={{ "font-size": "11.5px", "font-weight": "700" }}>
              ★ COORDINATOR // 主控对话
            </div>
            <div
              class="mono"
              style={{ "font-size": "10.5px", color: "var(--text-secondary)" }}
            >
              {activeProject()
                ? `聚焦: ${activeProject()!.name}`
                : `跨项目调度 · ${appStore.projects.length} 个项目`}
            </div>
          </div>
          <span class="kbd">0</span>
        </button>
      </div>
    </aside>
  );
}

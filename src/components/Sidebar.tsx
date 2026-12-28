import { For, Show } from "solid-js";
import {
  appStore,
  openNewConversation,
  projectName,
  scopedTasks,
  selectTask,
  setAppStore,
} from "../store/appStore";
import { formatMB, type Task } from "../types/protocol";

function reasonText(task: Task): string {
  if (task.blocked_kind === "quota") return "占盘超限";
  if (task.blocked_kind === "permission") return "请求授权";
  if (task.blocked_kind === "question") return "等待确认";
  if (task.stage.includes("重启中断")) return "重启中断";
  if (task.stage.includes("冲突")) return "合并冲突";
  if (task.state === "failed") return "执行失败";
  if (task.state === "done") return "待审阅";
  if (task.state === "reviewing") return "按批注修改";
  if (task.state === "queued") return "排队中";
  if (task.state === "merged") return "已合并";
  if (task.state === "archived") return "已归档";
  return task.stage || "运行中";
}

export function Sidebar() {
  const showProjectTag = () =>
    appStore.activeProjectId === "all" && appStore.projects.length > 1;

  const needYou = () =>
    scopedTasks().filter((t) => t.state === "blocked" || t.state === "failed");
  const ready = () => scopedTasks().filter((t) => t.state === "done");
  const running = () =>
    scopedTasks().filter(
      (t) =>
        t.state === "queued" || t.state === "running" || t.state === "reviewing",
    );
  const archived = () =>
    scopedTasks().filter((t) => t.state === "merged" || t.state === "archived");

  const dotClass = (t: Task) => {
    if (t.blocked_kind === "quota") return "quota";
    if (t.state === "failed") return "failed";
    if (t.state === "blocked") return t.blocked_kind ?? "blocked";
    if (t.state === "done") return "done";
    return "running dot-pulse";
  };

  return (
    <aside class="sidebar">
      <div class="sidebar-scroll">
        <button
          class={`new-chat-btn ${appStore.activeId === null ? "active" : ""}`}
          disabled={appStore.projects.length === 0 && appStore.mode === "demo"}
          onClick={() => openNewConversation()}
        >
          <span>+ 新会话</span>
          <span class="kbd">⌘N</span>
        </button>

        {/* 需要你 (Needs You, first) */}
        <Show when={needYou().length > 0}>
          <div class="group-header alert">
            <span>需要你</span>
            <span class="group-count">{needYou().length}</span>
          </div>
          <For each={needYou()}>
            {(task) => (
              <div
                class={`task-item-compact ${appStore.activeId === task.id ? "active" : ""}`}
                onClick={() => void selectTask(task.id)}
              >
                <div class="task-row-line">
                  <span class={`status-dot ${dotClass(task)}`} />
                  <span class="task-title">{task.title}</span>
                </div>
                <div class="task-row-sub">
                  <span class="task-row-reason">
                    <Show when={showProjectTag()}>
                      <span class="proj-tag">{projectName(task.project_id)}</span>
                    </Show>
                    {task.muted ? "已静音 · " : ""}
                    {reasonText(task)}
                  </span>
                </div>
              </div>
            )}
          </For>
        </Show>

        {/* 待验收 (Ready) */}
        <Show when={ready().length > 0}>
          <div class="group-header accept">
            <span>待验收</span>
            <span class="group-count">{ready().length}</span>
          </div>
          <For each={ready()}>
            {(task) => (
              <div
                class={`task-item-compact ${appStore.activeId === task.id ? "active" : ""}`}
                onClick={() => void selectTask(task.id)}
              >
                <div class="task-row-line">
                  <span class="status-dot done" />
                  <span class="task-title">{task.title}</span>
                </div>
                <div class="task-row-sub">
                  <span class="task-row-reason">
                    <Show when={showProjectTag()}>
                      <span class="proj-tag">{projectName(task.project_id)}</span>
                    </Show>
                    {reasonText(task)}
                  </span>
                  <span class="task-row-meta">{formatMB(task.disk_usage_bytes)}</span>
                </div>
              </div>
            )}
          </For>
        </Show>

        {/* 运行中 (Visibly alive at low contrast) */}
        <div
          class="group-header"
          onClick={() => setAppStore("runningCollapsed", (v) => !v)}
        >
          <span>
            {appStore.runningCollapsed ? "▸" : "▾"} 运行中
          </span>
          <span class="group-count">{running().length}</span>
        </div>
        <Show when={!appStore.runningCollapsed}>
          <Show
            when={running().length > 0}
            fallback={<div class="group-empty">暂无后台运行分身</div>}
          >
            <For each={running()}>
              {(task) => (
                <div
                  class={`task-item-compact ${appStore.activeId === task.id ? "active" : ""}`}
                  onClick={() => void selectTask(task.id)}
                >
                  <div class="task-row-line">
                    <span class={`status-dot ${dotClass(task)}`} />
                    <span class="task-title muted-text">{task.title}</span>
                  </div>
                  <div class="task-row-sub">
                    <span class="task-row-reason">
                      <Show when={showProjectTag()}>
                        <span class="proj-tag">{projectName(task.project_id)}</span>
                      </Show>
                      {reasonText(task)}
                    </span>
                  </div>
                </div>
              )}
            </For>
          </Show>
        </Show>
      </div>

      <div class="sidebar-bottom-bar">
        <Show when={archived().length > 0}>
          <button
            class="sidebar-link-btn"
            onClick={() => setAppStore("archiveCollapsed", (v) => !v)}
          >
            <span>
              {appStore.archiveCollapsed ? "▸" : "▾"} 已归档
            </span>
            <span class="group-count">{archived().length}</span>
          </button>
          <Show when={!appStore.archiveCollapsed}>
            <For each={archived()}>
              {(task) => (
                <div
                  class={`task-item-compact ${appStore.activeId === task.id ? "active" : ""}`}
                  onClick={() => void selectTask(task.id)}
                >
                  <div class="task-row-line">
                    <span class="status-dot" style={{ opacity: "0.4" }} />
                    <span class="task-title muted-text">{task.title}</span>
                  </div>
                  <div class="task-row-sub">
                    <span class="task-row-reason">{reasonText(task)}</span>
                  </div>
                </div>
              )}
            </For>
          </Show>
        </Show>

        <Show when={appStore.mode === "live"}>
          <button
            class="sidebar-link-btn"
            onClick={() => setAppStore("repoModalOpen", true)}
          >
            <span>管理仓库</span>
            <span style={{ color: "var(--text-muted)" }}>
              {appStore.projects.length}
            </span>
          </button>
        </Show>
      </div>
    </aside>
  );
}

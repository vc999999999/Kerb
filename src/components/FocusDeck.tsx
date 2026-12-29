import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import {
  appStore,
  cancelActiveTask,
  decisionTasks,
  ensureTaskDetail,
  expandedCapsule,
  getLatestAcceptance,
  getLatestConflictFiles,
  getUnresolvedDecision,
  openQuickDispatch,
  projectName,
  quickInitWorkspace,
  readyTasks,
  runningTasks,
  setAppStore,
  toggleExpandCard,
} from "../store/appStore";
import { formatMB, type Task } from "../types/protocol";
import { AcceptanceFocusCard } from "./deck/AcceptanceFocusCard";
import { DecisionFocusCard } from "./deck/DecisionFocusCard";
import { PlanFocusCard } from "./deck/PlanFocusCard";
import { RunningFocusCard } from "./deck/RunningFocusCard";

function formatElapsed(iso: string, nowMs: number): string {
  const start = Date.parse(iso);
  if (Number.isNaN(start)) return "0s";
  const secs = Math.max(0, Math.floor((nowMs - start) / 1000));
  if (secs < 60) return `${secs}s`;
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  return `${mins}m ${rem}s`;
}

function decisionReasonText(task: Task): string {
  const conflicts = getLatestConflictFiles(task.id);
  if (task.stage.includes("冲突") || conflicts.length > 0) return "Conflict";
  const dec = getUnresolvedDecision(task.id);
  const kind = dec?.kind ?? task.blocked_kind;
  if (kind === "quota") return `Quota · ${formatMB(task.disk_usage_bytes)}`;
  if (kind === "permission") return "Approval";
  if (kind === "question") return "Question";
  if (task.stage.includes("重启中断")) return "Interrupted";
  if (task.state === "failed") return "Failed";
  return "Waiting";
}

function readyTestShort(task: Task): { text: string; cls: string } {
  const acc = getLatestAcceptance(task.id);
  if (acc?.test_status === "passed") return { text: "PASSED", cls: "passed" };
  if (acc?.test_status === "failed") return { text: "FAILED", cls: "failed" };
  return { text: "READY", cls: "none" };
}

export function FocusDeck() {
  const [quickInitializing, setQuickInitializing] = createSignal(false);
  const [quickInitError, setQuickInitError] = createSignal<string | null>(null);
  const [nowMs, setNowMs] = createSignal(Date.now());

  const showProjectTag = () =>
    appStore.activeProjectId === "all" && appStore.projects.length > 1;

  const pendingPlan = () => {
    const s = appStore.activePlanSession;
    if (!s || s.dispatchedTaskIds) return null;
    if (appStore.activeProjectId !== "all" && s.projectId !== appStore.activeProjectId) {
      return null;
    }
    return s;
  };

  const decisions = () => decisionTasks();
  const readies = () => readyTasks();
  const runnings = () => runningTasks();

  const decisionGroupCount = () => decisions().length + (pendingPlan() ? 1 : 0);
  const totalCount = () => decisionGroupCount() + readies().length + runnings().length;

  const expandedGroup = createMemo<"none" | "decision" | "ready" | "running">(() => {
    const active = expandedCapsule();
    if (!active) return "none";
    if (active.kind === "decision" || active.kind === "plan") return "decision";
    if (active.kind === "acceptance") return "ready";
    return "running";
  });

  createEffect(() => {
    for (const t of decisions()) {
      if (!appStore.taskDetails[t.id]) void ensureTaskDetail(t.id);
    }
    for (const t of readies()) {
      if (!appStore.taskDetails[t.id]) void ensureTaskDetail(t.id);
    }
  });

  createEffect(() => {
    if (runnings().length === 0) return;
    setNowMs(Date.now());
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    onCleanup(() => window.clearInterval(id));
  });

  const handleQuickInit = async () => {
    setQuickInitializing(true);
    setQuickInitError(null);
    try {
      await quickInitWorkspace();
      openQuickDispatch();
    } catch (err) {
      setQuickInitError(err instanceof Error ? err.message : String(err));
    } finally {
      setQuickInitializing(false);
    }
  };

  return (
    <main class={`capsule-stage ${totalCount() === 0 ? "empty" : ""}`}>
      <Show
        when={!(appStore.mode === "live" && appStore.projects.length === 0)}
        fallback={
          <div class="empty-card focus-onboarding">
            <h1 class="empty-title">Welcome to Kerb</h1>
            <p class="empty-desc">
              Create a default workspace automatically, or pick any local folder or Git repository.
            </p>
            <Show when={quickInitError()}>
              <div class="composer-inline-error" role="alert">
                {quickInitError()}
              </div>
            </Show>
            <div class="card-actions">
              <button
                type="button"
                class="btn primary"
                disabled={quickInitializing()}
                onClick={() => void handleQuickInit()}
              >
                {quickInitializing() ? "Starting…" : "Quick Start"}
              </button>
              <button
                type="button"
                class="btn"
                onClick={() => setAppStore("repoModalOpen", true)}
              >
                Open Folder
              </button>
            </div>
          </div>
        }
      >
        <Show
          when={totalCount() > 0}
          fallback={
            <div class="queue-zero" role="status">
              <div class="queue-zero-mark" aria-hidden="true" />
              <div class="queue-zero-title">All Clear</div>
              <div class="queue-zero-sub">
                Press ⌘N to start a task · T to switch theme
              </div>
              <button
                type="button"
                class="btn primary sm queue-zero-btn"
                onClick={() => openQuickDispatch()}
              >
                <span>New Task</span>
                <span class="kbd">⌘N</span>
              </button>
            </div>
          }
        >
          <div class="capsule-board" data-expanded-group={expandedGroup()}>
            {/* Column 1: Decision */}
            <section
              class={`capsule-group capsule-lane decision ${expandedGroup() === "decision" ? "is-expanded" : ""}`}
              data-group="decision"
            >
              <div class="capsule-group-head decision">
                <span class="capsule-group-label">
                  <span class="pill-dot decision" />
                  <span>Decision</span>
                </span>
                <span class="capsule-group-count mono">{decisionGroupCount()}</span>
              </div>

              <div class="capsule-list">
                <Show
                  when={decisionGroupCount() > 0}
                  fallback={<div class="lane-empty">No decisions</div>}
                >
                  <Show when={pendingPlan()}>
                    {(planSession) => {
                      const cardId = () => `plan:${planSession().plan.plan_id}`;
                      const expanded = () => appStore.expandedCardId === cardId();
                      return (
                        <div
                          class={`task-capsule plan ${expanded() ? "expanded" : ""}`}
                          data-card-id={cardId()}
                        >
                          <div
                            class="capsule-row"
                            role="button"
                            tabIndex={0}
                            aria-expanded={expanded()}
                            onClick={() => toggleExpandCard(cardId())}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" || e.key === " ") {
                                e.preventDefault();
                                toggleExpandCard(cardId());
                              }
                            }}
                          >
                            <div class="capsule-row-top">
                              <span class="capsule-chevron">{expanded() ? "▾" : "▸"}</span>
                              <span class="pill-dot plan" />
                              <span class="capsule-title">{planSession().plan.original_prompt}</span>
                            </div>
                            <div class="capsule-row-meta">
                              <Show when={showProjectTag()}>
                                <span class="proj-tag">{projectName(planSession().projectId)}</span>
                              </Show>
                              <span class="capsule-chip plan">
                                Plan · {planSession().plan.items.length} tasks
                              </span>
                            </div>
                          </div>

                          <Show when={expanded()}>
                            <div class="capsule-body">
                              <PlanFocusCard
                                projectId={planSession().projectId}
                                plan={planSession().plan}
                                embedded
                              />
                            </div>
                          </Show>
                        </div>
                      );
                    }}
                  </Show>

                  <For each={decisions()}>
                    {(task) => {
                      const cardId = `task:${task.id}`;
                      const expanded = () => appStore.expandedCardId === cardId;
                      const isQuota = () => task.blocked_kind === "quota";
                      return (
                        <div
                          class={`task-capsule decision ${isQuota() ? "quota" : ""} ${expanded() ? "expanded" : ""}`}
                          data-card-id={cardId}
                        >
                          <div
                            class="capsule-row"
                            role="button"
                            tabIndex={0}
                            aria-expanded={expanded()}
                            onClick={() => toggleExpandCard(cardId)}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" || e.key === " ") {
                                e.preventDefault();
                                toggleExpandCard(cardId);
                              }
                            }}
                          >
                            <div class="capsule-row-top">
                              <span class="capsule-chevron">{expanded() ? "▾" : "▸"}</span>
                              <span class={`pill-dot ${isQuota() ? "quota" : "decision"}`} />
                              <span class="capsule-title">{task.title}</span>
                            </div>
                            <div class="capsule-row-meta">
                              <Show when={showProjectTag()}>
                                <span class="proj-tag">{projectName(task.project_id)}</span>
                              </Show>
                              <span class={`capsule-chip ${isQuota() ? "quota" : "decision"}`}>
                                {decisionReasonText(task)}
                              </span>
                            </div>
                          </div>

                          <Show when={expanded()}>
                            <div class="capsule-body">
                              <DecisionFocusCard task={task} embedded />
                            </div>
                          </Show>
                        </div>
                      );
                    }}
                  </For>
                </Show>
              </div>
            </section>

            {/* Column 2: Ready */}
            <section
              class={`capsule-group capsule-lane ready ${expandedGroup() === "ready" ? "is-expanded" : ""}`}
              data-group="ready"
            >
              <div class="capsule-group-head ready">
                <span class="capsule-group-label">
                  <span class="pill-dot ready" />
                  <span>Ready</span>
                </span>
                <span class="capsule-group-count mono">{readies().length}</span>
              </div>

              <div class="capsule-list">
                <Show
                  when={readies().length > 0}
                  fallback={<div class="lane-empty">Nothing ready</div>}
                >
                  <For each={readies()}>
                    {(task) => {
                      const cardId = `task:${task.id}`;
                      const expanded = () => appStore.expandedCardId === cardId;
                      const acc = () => getLatestAcceptance(task.id);
                      const fileCount = () => acc()?.changed_files?.length ?? 0;
                      const testInfo = () => readyTestShort(task);
                      return (
                        <div
                          class={`task-capsule ready ${expanded() ? "expanded" : ""}`}
                          data-card-id={cardId}
                        >
                          <div
                            class="capsule-row"
                            role="button"
                            tabIndex={0}
                            aria-expanded={expanded()}
                            onClick={() => toggleExpandCard(cardId)}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" || e.key === " ") {
                                e.preventDefault();
                                toggleExpandCard(cardId);
                              }
                            }}
                          >
                            <div class="capsule-row-top">
                              <span class="capsule-chevron">{expanded() ? "▾" : "▸"}</span>
                              <span class="pill-dot ready" />
                              <span class="capsule-title">{task.title}</span>
                            </div>
                            <div class="capsule-row-meta">
                              <Show when={showProjectTag()}>
                                <span class="proj-tag">{projectName(task.project_id)}</span>
                              </Show>
                              <span class={`focus-test-badge ${testInfo().cls}`}>
                                {testInfo().text}
                              </span>
                              <Show when={fileCount() > 0}>
                                <span class="capsule-meta mono">{fileCount()} files</span>
                              </Show>
                              <span class="capsule-meta mono">
                                {formatMB(acc()?.disk_usage_bytes ?? task.disk_usage_bytes)}
                              </span>
                            </div>
                          </div>

                          <Show when={expanded()}>
                            <div class="capsule-body">
                              <AcceptanceFocusCard task={task} embedded />
                            </div>
                          </Show>
                        </div>
                      );
                    }}
                  </For>
                </Show>
              </div>
            </section>

            {/* Column 3: Running */}
            <section
              class={`capsule-group capsule-lane running ${expandedGroup() === "running" ? "is-expanded" : ""}`}
              data-group="running"
            >
              <div class="capsule-group-head running">
                <span class="capsule-group-label">
                  <span class="pill-dot running" />
                  <span>Running</span>
                </span>
                <span class="capsule-group-count mono">{runnings().length}</span>
              </div>

              <div class="capsule-list">
                <Show
                  when={runnings().length > 0}
                  fallback={<div class="lane-empty">No active tasks</div>}
                >
                  <For each={runnings()}>
                    {(task) => {
                      const cardId = `task:${task.id}`;
                      const expanded = () => appStore.expandedCardId === cardId;
                      return (
                        <div
                          class={`task-capsule running ${expanded() ? "expanded" : ""}`}
                          data-card-id={cardId}
                        >
                          <div
                            class="capsule-row"
                            role="button"
                            tabIndex={0}
                            aria-expanded={expanded()}
                            onClick={() => toggleExpandCard(cardId)}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" || e.key === " ") {
                                e.preventDefault();
                                toggleExpandCard(cardId);
                              }
                            }}
                          >
                            <div class="capsule-row-top">
                              <span class="capsule-chevron">{expanded() ? "▾" : "▸"}</span>
                              <span class="pill-dot running live-breath" />
                              <span class="capsule-title muted">{task.title}</span>
                              <button
                                type="button"
                                class="btn ghost sm capsule-abort-btn"
                                onClick={(e) => {
                                  e.stopPropagation();
                                  void cancelActiveTask(task.id);
                                }}
                              >
                                Abort
                              </button>
                            </div>
                            <div class="capsule-row-meta">
                              <Show when={showProjectTag()}>
                                <span class="proj-tag">{projectName(task.project_id)}</span>
                              </Show>
                              <span class="capsule-stage">{task.stage || "Running"}</span>
                              <span class="capsule-meta mono">
                                {formatElapsed(task.updated_at || task.created_at, nowMs())}
                              </span>
                              <span class="capsule-meta mono">
                                {formatMB(task.disk_usage_bytes)}
                              </span>
                            </div>
                            <Show when={!expanded()}>
                              <span class="capsule-shimmer" aria-hidden="true" />
                            </Show>
                          </div>

                          <Show when={expanded()}>
                            <div class="capsule-body">
                              <RunningFocusCard task={task} embedded />
                            </div>
                          </Show>
                        </div>
                      );
                    }}
                  </For>
                </Show>
              </div>
            </section>
          </div>
        </Show>
      </Show>
    </main>
  );
}

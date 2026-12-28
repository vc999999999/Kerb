import { createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import {
  activeProject,
  appStore,
  cancelPlan,
  confirmPlanItems,
  dispatchNewTask,
  projectName,
  scopedCoordinatorEvents,
  selectTask,
  setAppStore,
  visibleTasks,
} from "../store/appStore";
import {
  formatHHMM,
  formatMB,
  type PlanPreviewPayload,
  type PlanTaskItem,
} from "../types/protocol";

function PlanPreviewCard(props: {
  projectId: string;
  plan: PlanPreviewPayload;
  timestamp: string;
  projLabel: string;
  confirmedTaskIds?: string[];
  isLatestPending: boolean;
}) {
  const [items, setItems] = createSignal<PlanTaskItem[]>(
    props.plan.items.map((it) => ({ ...it })),
  );
  const [selectedIds, setSelectedIds] = createSignal<Set<string>>(
    new Set(props.plan.items.map((it) => it.id)),
  );
  const [localStatus, setLocalStatus] = createSignal<"pending" | "confirmed" | "cancelled">(
    "pending",
  );
  const [busy, setBusy] = createSignal(false);

  const effectiveStatus = () =>
    props.confirmedTaskIds ? "confirmed" : localStatus();

  const chosenItems = () => items().filter((it) => selectedIds().has(it.id));

  const toggleItem = (id: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const removeItem = (id: string) => {
    setItems((list) => list.filter((it) => it.id !== id));
    setSelectedIds((prev) => {
      const next = new Set(prev);
      next.delete(id);
      return next;
    });
  };

  const updateTitle = (id: string, title: string) => {
    setItems((list) => list.map((it) => (it.id === id ? { ...it, title } : it)));
  };

  const handleConfirm = async () => {
    const picked = chosenItems();
    if (picked.length === 0 || busy() || effectiveStatus() !== "pending") return;
    setBusy(true);
    try {
      await confirmPlanItems(props.projectId, picked, props.plan.plan_id);
      setLocalStatus("confirmed");
    } finally {
      setBusy(false);
    }
  };

  const handleCancel = async () => {
    if (busy() || effectiveStatus() !== "pending") return;
    setBusy(true);
    try {
      await cancelPlan(props.projectId, props.plan.plan_id);
      setLocalStatus("cancelled");
    } finally {
      setBusy(false);
    }
  };

  onMount(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!props.isLatestPending) return;
      if (
        appStore.paletteOpen ||
        appStore.settingsModalOpen ||
        appStore.repoModalOpen ||
        appStore.mergeModalTaskId !== null ||
        appStore.drawerTaskId !== null
      ) {
        return;
      }
      const tag = (document.activeElement?.tagName ?? "").toUpperCase();
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return;
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      if (effectiveStatus() !== "pending") return;
      if (e.key === "y" || e.key === "Y") {
        e.preventDefault();
        void handleConfirm();
      }
    };
    window.addEventListener("keydown", onKey);
    onCleanup(() => window.removeEventListener("keydown", onKey));
  });

  return (
    <div class="card decision quota">
      <div class="card-banner">
        <span>PLAN PREVIEW // 拆解确认卡{props.projLabel}</span>
        <span>{formatHHMM(props.timestamp)}</span>
      </div>
      <div class="card-body">
        <Show
          when={effectiveStatus() === "pending"}
          fallback={
            <div class="mono" style={{ "font-size": "12px", color: "var(--text-secondary)" }}>
              {effectiveStatus() === "confirmed"
                ? `✓ 已确认并并发派发 ${(props.confirmedTaskIds ?? chosenItems()).length} 个 Worktree 任务。`
                : "× 已取消本次拆解计划。"}
            </div>
          }
        >
          <Show when={(props.plan.conflict_notes ?? []).length > 0}>
            <div
              class="mono"
              style={{
                "font-size": "11px",
                color: "var(--sig-quota)",
                "margin-bottom": "8px",
              }}
            >
              <For each={props.plan.conflict_notes ?? []}>
                {(note) => <div>⚠ {note}</div>}
              </For>
            </div>
          </Show>
          <div style={{ display: "flex", "flex-direction": "column", gap: "8px" }}>
            <For each={items()}>
              {(it, idx) => (
                <div
                  class="code-box"
                  style={{
                    display: "flex",
                    "flex-direction": "column",
                    gap: "4px",
                    padding: "8px 10px",
                    opacity: selectedIds().has(it.id) ? "1" : "0.55",
                  }}
                >
                  <div style={{ display: "flex", gap: "6px", "align-items": "center" }}>
                    <input
                      type="checkbox"
                      checked={selectedIds().has(it.id)}
                      onChange={() => toggleItem(it.id)}
                    />
                    <span class="pill quota">#{idx() + 1}</span>
                    <Show when={it.template}>
                      <span class="pill running">{it.template}</span>
                    </Show>
                    <input
                      type="text"
                      value={it.title}
                      onInput={(e) => updateTitle(it.id, e.currentTarget.value)}
                      style={{
                        flex: 1,
                        background: "var(--bg-canvas)",
                        border: "1px solid var(--border-subtle)",
                        color: "var(--text-primary)",
                        padding: "3px 6px",
                        "font-family": "var(--font-mono)",
                        "font-size": "11.5px",
                      }}
                    />
                    <button
                      class="btn ghost"
                      onClick={() => removeItem(it.id)}
                      title="移除此子任务"
                    >
                      ×
                    </button>
                  </div>
                  <div class="mono" style={{ "font-size": "10.5px", color: "var(--text-muted)" }}>
                    scope: {it.scope_hint || "auto"} · quota: {it.disk_limit_mb}MB / {it.timeout_secs}s / {it.max_errors}err
                  </div>
                </div>
              )}
            </For>
          </div>
          <div class="card-actions">
            <button
              class="btn primary"
              disabled={busy() || chosenItems().length === 0}
              onClick={() => void handleConfirm()}
            >
              确认并并发派发 {chosenItems().length} 个任务 <span class="kbd">Y</span>
            </button>
            <button
              class="btn ghost"
              disabled={busy()}
              onClick={() => void handleCancel()}
            >
              取消
            </button>
          </div>
        </Show>
      </div>
    </div>
  );
}

interface DispatchedTaskRef {
  id: string;
  title: string;
  branch: string;
}

export function CoordinatorView() {
  const showProjectTag = () =>
    appStore.activeProjectId === "all" && appStore.projects.length > 1;

  const confirmedPlanMap = createMemo(() => {
    const map = new Map<string, string[]>();
    for (const ev of scopedCoordinatorEvents()) {
      if (ev.kind === "plan_confirmed") {
        const pid = String(ev.payload.plan_id ?? "");
        const ids = (ev.payload.dispatched_task_ids as string[] | undefined) ?? [];
        if (pid) map.set(pid, ids);
      }
    }
    return map;
  });

  const latestPendingPlanId = createMemo(() => {
    const confirmed = confirmedPlanMap();
    const events = scopedCoordinatorEvents();
    for (let i = events.length - 1; i >= 0; i--) {
      const ev = events[i];
      const role = String(ev.payload.role ?? "");
      if ((ev.kind === "plan_proposed" || role === "plan_preview") && ev.payload.plan) {
        const plan = ev.payload.plan as unknown as PlanPreviewPayload;
        if (plan?.plan_id && !confirmed.has(plan.plan_id)) {
          return plan.plan_id;
        }
      }
    }
    return null;
  });

  const handleCheckProgress = async () => {
    const focused = activeProject();
    if (focused) {
      await dispatchNewTask("查进度", focused.id);
    } else {
      for (const proj of appStore.projects) {
        await dispatchNewTask("查进度", proj.id);
      }
    }
  };

  return (
    <>
      <div class="canvas-header">
        <div class="canvas-title-wrap">
          <div class="canvas-title">
            ★ COORDINATOR //{" "}
            {activeProject()
              ? activeProject()!.name
              : `ALL PROJECTS (${appStore.projects.length})`}
          </div>
          <div class="canvas-sub">
            <span>非阻塞异步并行调度</span>
            <span>
              模型：{appStore.globalSettings?.model_label ?? "全局统一配置"}
            </span>
            <span>活跃 Worktree: {visibleTasks().length}</span>
          </div>
        </div>
        <div class="canvas-actions">
          <button
            class="btn ghost"
            onClick={() => void handleCheckProgress()}
            title="立即汇总当前视图下的所有任务状态（不阻塞后台运行）"
          >
            查进度
          </button>
          <button
            class="btn"
            onClick={() => setAppStore("settingsModalOpen", true)}
          >
            指令 &amp; 全局设置
          </button>
        </div>
      </div>
      <div class="stream">
        <div class="stream-inner">
          <For each={scopedCoordinatorEvents()}>
            {(ev) => {
              if (ev.kind === "plan_confirmed") {
                return null;
              }
              const role = () => String(ev.payload.role ?? "bot");
              const text = () => String(ev.payload.text ?? "");
              const projLabel = () =>
                showProjectTag() ? ` · ${projectName(ev.project_id)}` : "";
              const transition = () =>
                typeof ev.payload.transition === "string"
                  ? ev.payload.transition
                  : null;
              const targetId = () =>
                typeof ev.payload.target_task_id === "string"
                  ? ev.payload.target_task_id
                  : null;
              const targetTitle = () =>
                String(ev.payload.target_task_title ?? "任务");
              const summary = () => String(ev.payload.summary ?? text());
              const dispatched = () =>
                (ev.payload.dispatched_tasks as DispatchedTaskRef[] | undefined) ??
                [];
              const isPlanProposed = () =>
                (ev.kind === "plan_proposed" || role() === "plan_preview") &&
                Boolean(ev.payload.plan);

              return (
                <Show
                  when={isPlanProposed()}
                  fallback={
                    <Show
                      when={role() === "transition"}
                      fallback={
                        <div class={`card ${role() === "user" ? "user-msg" : ""}`}>
                          <div class="card-banner">
                            <span>
                              {role() === "user" ? "YOU" : "COORDINATOR"}
                              {projLabel()}
                            </span>
                            <span>{formatHHMM(ev.timestamp)}</span>
                          </div>
                          <div class="card-body">
                            <p class="card-summary" style={{ "white-space": "pre-line" }}>
                              {text()}
                            </p>
                            <Show when={dispatched().length > 0}>
                              <div class="file-list">
                                <For each={dispatched()}>
                                  {(d) => (
                                    <div
                                      class="file-row"
                                      onClick={() => void selectTask(d.id)}
                                    >
                                      <span>{d.title}</span>
                                      <span style={{ color: "var(--text-secondary)" }}>
                                        {d.branch} →
                                      </span>
                                    </div>
                                  )}
                                </For>
                              </div>
                            </Show>
                          </div>
                        </div>
                      }
                    >
                      <div
                        class={`card ${transition() === "done" ? "acceptance" : "decision"} ${ev.payload.blocked_kind === "quota" ? "quota" : ""}`}
                      >
                        <div class="card-banner">
                          <span>
                            {transition() === "done"
                              ? "TRANSITION // READY TO ACCEPT"
                              : `TRANSITION // ${(transition() ?? "BLOCKED").toUpperCase()}`}
                            {projLabel()}
                          </span>
                          <span>{formatHHMM(ev.timestamp)}</span>
                        </div>
                        <div class="card-body">
                          <div
                            class="mono"
                            style={{ "font-size": "12px", "font-weight": "700" }}
                          >
                            {targetTitle()}
                            <Show when={typeof ev.payload.disk_usage_bytes === "number"}>
                              <span
                                style={{
                                  "font-weight": "400",
                                  color: "var(--text-secondary)",
                                  "margin-left": "8px",
                                }}
                              >
                                {formatMB(Number(ev.payload.disk_usage_bytes))}
                              </span>
                            </Show>
                          </div>
                          <p class="card-summary">{summary()}</p>
                          <Show when={targetId()}>
                            <div class="card-actions">
                              <button
                                class={`btn ${transition() === "done" ? "done" : "primary"}`}
                                onClick={() => void selectTask(targetId()!)}
                              >
                                跳转处理 →
                              </button>
                            </div>
                          </Show>
                        </div>
                      </div>
                    </Show>
                  }
                >
                  {(() => {
                    const plan = ev.payload.plan as unknown as PlanPreviewPayload;
                    return (
                      <PlanPreviewCard
                        projectId={ev.project_id}
                        plan={plan}
                        timestamp={ev.timestamp}
                        projLabel={projLabel()}
                        confirmedTaskIds={confirmedPlanMap().get(plan.plan_id)}
                        isLatestPending={latestPendingPlanId() === plan.plan_id}
                      />
                    );
                  })()}
                </Show>
              );
            }}
          </For>
        </div>
      </div>
    </>
  );
}

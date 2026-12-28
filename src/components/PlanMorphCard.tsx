import { createEffect, createSignal, For, Show } from "solid-js";
import {
  appStore,
  cancelActiveTask,
  confirmPlanItems,
  selectTask,
  setAppStore,
  showActionError,
} from "../store/appStore";
import type { PlanTaskItem } from "../types/protocol";

export function PlanMorphCard() {
  const session = () => appStore.activePlanSession;
  const [items, setItems] = createSignal<PlanTaskItem[]>([]);
  const [selectedIds, setSelectedIds] = createSignal<Set<string>>(new Set<string>());
  const [busy, setBusy] = createSignal(false);

  createEffect(() => {
    const s = session();
    if (!s || s.dispatchedTaskIds) return;
    setItems(s.plan.items.map((it) => ({ ...it })));
    setSelectedIds(new Set<string>(s.plan.items.map((it) => it.id)));
  });

  const chosenItems = () => items().filter((it) => selectedIds().has(it.id));

  const liveTasks = () => {
    const ids = session()?.dispatchedTaskIds;
    if (!ids) return [];
    return ids
      .map((id) => appStore.tasks.find((t) => t.id === id))
      .filter((t): t is NonNullable<typeof t> => Boolean(t));
  };

  const handleConfirm = async () => {
    const s = session();
    const picked = chosenItems();
    if (!s || picked.length === 0 || busy()) return;
    setBusy(true);
    try {
      const created = await confirmPlanItems(s.projectId, picked, s.plan.plan_id);
      setAppStore("activePlanSession", {
        projectId: s.projectId,
        plan: s.plan,
        dispatchedTaskIds: created.map((t) => t.id),
      });
    } catch (err) {
      showActionError(err);
    } finally {
      setBusy(false);
    }
  };

  const handleStopAll = () => {
    for (const t of liveTasks()) {
      if (t.state === "running" || t.state === "queued" || t.state === "reviewing") {
        void cancelActiveTask(t.id);
      }
    }
  };

  const anyRunning = () =>
    liveTasks().some(
      (t) => t.state === "running" || t.state === "queued" || t.state === "reviewing",
    );

  return (
    <Show when={session()}>
      {(s) => (
        <div class={`plan-card ${s().dispatchedTaskIds ? "running" : ""}`}>
          <div class="card-banner">
            <span>
              {s().dispatchedTaskIds
                ? `并行执行中 · ${liveTasks().length} 个独立线程`
                : `拆解计划 · 确认后并行启动`}
            </span>
            <Show
              when={s().dispatchedTaskIds}
              fallback={
                <span style={{ color: "var(--text-muted)", "font-weight": "400" }}>
                  可勾选或改标题
                </span>
              }
            >
              <span style={{ color: "var(--sig-done)", "font-weight": "500" }}>
                {liveTasks().filter((t) => t.state === "done" || t.state === "merged").length} /{" "}
                {liveTasks().length} 已完成
              </span>
            </Show>
          </div>

          <div class="card-body">
            <Show
              when={!s().dispatchedTaskIds}
              fallback={
                <>
                  <div style={{ display: "flex", "flex-direction": "column", gap: "6px" }}>
                    <For each={liveTasks()}>
                      {(t) => (
                        <div
                          class="plan-step-row"
                          onClick={() => void selectTask(t.id)}
                        >
                          <span style={{ display: "inline-flex", "align-items": "center", gap: "8px", "min-width": 0 }}>
                            <span
                              class={`status-dot ${
                                t.state === "done"
                                  ? "done"
                                  : t.state === "blocked" || t.state === "failed"
                                    ? "blocked"
                                    : "running dot-pulse"
                              }`}
                            />
                            <span style={{ "font-weight": "500", overflow: "hidden", "text-overflow": "ellipsis", "white-space": "nowrap" }}>
                              {t.title}
                            </span>
                          </span>
                          <span style={{ color: "var(--text-muted)", "font-size": "11.5px", "flex-shrink": 0 }}>
                            {t.stage} →
                          </span>
                        </div>
                      )}
                    </For>
                  </div>
                  <div class="card-actions" style={{ "justify-content": "space-between" }}>
                    <span style={{ "font-size": "11.5px", color: "var(--text-muted)" }}>
                      点击任意一行可进入该分身对话
                    </span>
                    <div style={{ display: "flex", gap: "6px" }}>
                      <Show when={anyRunning()}>
                        <button class="btn danger sm" onClick={handleStopAll}>
                          全部停止
                        </button>
                      </Show>
                      <button
                        class="btn ghost sm"
                        onClick={() => setAppStore("activePlanSession", null)}
                      >
                        收起
                      </button>
                    </div>
                  </div>
                </>
              }
            >
              <Show when={(s().plan.conflict_notes ?? []).length > 0}>
                <div
                  style={{
                    padding: "7px 10px",
                    "border-radius": "var(--radius-sm)",
                    background: "var(--sig-quota-bg)",
                    color: "var(--sig-quota)",
                    "font-size": "12px",
                  }}
                >
                  <For each={s().plan.conflict_notes ?? []}>
                    {(n) => <div>{n}</div>}
                  </For>
                </div>
              </Show>

              <div style={{ display: "flex", "flex-direction": "column", gap: "7px" }}>
                <For each={items()}>
                  {(item, idx) => (
                    <div
                      class="plan-item"
                      style={{ opacity: selectedIds().has(item.id) ? "1" : "0.52" }}
                    >
                      <div class="plan-item-row">
                        <input
                          type="checkbox"
                          checked={selectedIds().has(item.id)}
                          onChange={() =>
                            setSelectedIds((prev) => {
                              const next = new Set<string>(prev);
                              if (next.has(item.id)) next.delete(item.id);
                              else next.add(item.id);
                              return next;
                            })
                          }
                        />
                        <span class="pill">#{idx() + 1}</span>
                        <Show when={item.template}>
                          <span class="pill">{item.template}</span>
                        </Show>
                        <input
                          class="field-input"
                          style={{ flex: 1, padding: "4px 8px", "font-size": "12.5px" }}
                          type="text"
                          value={item.title}
                          onInput={(e) => {
                            const val = e.currentTarget.value;
                            setItems((list) =>
                              list.map((it) =>
                                it.id === item.id ? { ...it, title: val } : it,
                              ),
                            );
                          }}
                        />
                        <button
                          class="btn ghost sm"
                          onClick={() => {
                            setItems((list) => list.filter((it) => it.id !== item.id));
                            setSelectedIds((prev) => {
                              const next = new Set<string>(prev);
                              next.delete(item.id);
                              return next;
                            });
                          }}
                        >
                          移除
                        </button>
                      </div>
                      <div style={{ "font-size": "11px", color: "var(--text-muted)" }}>
                        {item.scope_hint || "自动范围"} · 配额 {item.disk_limit_mb} MB / {item.timeout_secs}s
                      </div>
                    </div>
                  )}
                </For>
              </div>

              <div class="card-actions" style={{ "justify-content": "flex-end" }}>
                <button
                  class="btn ghost sm"
                  disabled={busy()}
                  onClick={() => setAppStore("activePlanSession", null)}
                >
                  取消
                </button>
                <button
                  class="btn primary sm"
                  disabled={busy() || chosenItems().length === 0}
                  onClick={() => void handleConfirm()}
                >
                  {busy() ? "启动中…" : `开始执行 ${chosenItems().length} 个任务 ⏎`}
                </button>
              </div>
            </Show>
          </div>
        </div>
      )}
    </Show>
  );
}

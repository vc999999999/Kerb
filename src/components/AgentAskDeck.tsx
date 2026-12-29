import { createEffect, createSignal, For, Show } from "solid-js";
import {
  appStore,
  ensureTaskDetail,
  projectName,
  replyCustomToDecision,
  resolveDecision,
  selectTask,
  showActionError,
} from "../store/appStore";
import type { DecisionRequiredPayload, Task } from "../types/protocol";

export function AgentAskDeck(props: { tasks: Task[] }) {
  const [frontId, setFrontId] = createSignal<string | null>(null);
  const [customReply, setCustomReply] = createSignal("");
  const [sendingCustom, setSendingCustom] = createSignal(false);

  // Keep frontId pointed at a valid task in the deck
  createEffect(() => {
    const list = props.tasks;
    if (list.length === 0) {
      setFrontId(null);
      return;
    }
    if (!frontId() || !list.some((t) => t.id === frontId())) {
      setFrontId(list[0].id);
    }
    for (const t of list) {
      if (!appStore.taskDetails[t.id]) {
        void ensureTaskDetail(t.id);
      }
    }
  });

  const ordered = () => {
    const fid = frontId();
    const first = props.tasks.find((t) => t.id === fid) ?? props.tasks[0];
    if (!first) return [];
    return [first, ...props.tasks.filter((t) => t.id !== first.id)];
  };

  const frontTask = () => ordered()[0] ?? null;
  const peekTasks = () => ordered().slice(1, 3);

  const unresolvedFor = (taskId: string): DecisionRequiredPayload | null => {
    const detail = appStore.taskDetails[taskId];
    if (!detail) return null;
    const resolved = new Set<string>();
    for (const ev of detail.events) {
      if (ev.kind === "decision_resolved" && typeof ev.payload.card_id === "string") {
        resolved.add(ev.payload.card_id);
      }
    }
    for (let i = detail.events.length - 1; i >= 0; i--) {
      const ev = detail.events[i];
      if (ev.kind !== "decision_required" && ev.kind !== "error") continue;
      const p = ev.payload as unknown as DecisionRequiredPayload;
      if (p?.card_id && !resolved.has(p.card_id)) return p;
    }
    return null;
  };

  const handleCustomSubmit = async (taskId: string) => {
    const body = customReply().trim();
    if (!body || sendingCustom()) return;
    setSendingCustom(true);
    try {
      await replyCustomToDecision(taskId, body);
      setCustomReply("");
    } catch (err) {
      showActionError(err);
    } finally {
      setSendingCustom(false);
    }
  };

  return (
    <Show when={frontTask()}>
      {(task) => {
        const decision = () => unresolvedFor(task().id);
        const isQuota = () => decision()?.kind === "quota" || task().blocked_kind === "quota";
        return (
          <div class="ask-deck">
            <div class="ask-deck-header">
              <span class="card-banner-title">
                <span class={`status-dot ${isQuota() ? "quota" : "blocked"}`} />
                <span>需要你拍板 · {props.tasks.length} 个分身正在等待</span>
              </span>
              <span style={{ color: "var(--text-muted)", "font-weight": "400", "font-size": "12px" }}>
                可直接按键 Y / E / N 处理
              </span>
            </div>

            <div class="ask-deck-stack">
              <div class={`ask-card-front ${isQuota() ? "quota" : ""}`}>
                <div class="ask-card-left">
                  <div style={{ display: "flex", "align-items": "center", "justify-content": "space-between", gap: "8px" }}>
                    <div style={{ display: "flex", "align-items": "center", gap: "8px", "min-width": 0 }}>
                      <span class={`status-dot ${isQuota() ? "quota" : "blocked"}`} />
                      <span class="ask-card-title">
                        {task().title}
                      </span>
                    </div>
                    <button
                      class="btn ghost sm"
                      onClick={() => void selectTask(task().id)}
                    >
                      进入线程 →
                    </button>
                  </div>

                  <div style={{ "font-size": "11.5px", color: "var(--text-muted)" }}>
                    {projectName(task().project_id)} · {task().branch_name}
                  </div>

                  <p class="card-summary">
                    {decision()?.summary ??
                      task().last_error_summary ??
                      task().stage ??
                      "任务已暂停，等待你的决定。"}
                  </p>

                  <Show when={decision()}>
                    {(dec) => (
                      <div class="card-actions">
                        <For each={dec().actions}>
                          {(act) => (
                            <button
                              class={`btn sm ${act.style ?? ""}`}
                              onClick={() =>
                                void resolveDecision(
                                  task().id,
                                  dec().card_id,
                                  dec().kind,
                                  act.id,
                                  act.label,
                                )
                              }
                            >
                              {act.label}
                              <Show when={act.key}>
                                <span class="kbd">{act.key}</span>
                              </Show>
                            </button>
                          )}
                        </For>
                      </div>
                    )}
                  </Show>

                  <div class="decision-custom-row">
                    <input
                      class="decision-custom-input"
                      type="text"
                      value={customReply()}
                      onInput={(e) => setCustomReply(e.currentTarget.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" && !e.isComposing) {
                          e.preventDefault();
                          void handleCustomSubmit(task().id);
                        }
                      }}
                      placeholder="其他想法… 直接告诉它怎么改"
                    />
                    <button
                      class="btn ghost sm"
                      disabled={sendingCustom() || !customReply().trim()}
                      onClick={() => void handleCustomSubmit(task().id)}
                    >
                      回复
                    </button>
                  </div>
                </div>

                <div class="ask-card-right">
                  <span style={{ "font-size": "11px", "font-weight": "600", color: "var(--text-muted)" }}>
                    上下文预览
                  </span>
                  <pre class="code-box" style={{ flex: 1, "max-height": "190px", overflow: "auto" }}>
                    {decision()?.context_preview || task().stage || "暂无更多上下文。"}
                  </pre>
                </div>
              </div>

              <For each={peekTasks()}>
                {(pTask, idx) => (
                  <div
                    class={`ask-card-peek ${idx() === 1 ? "depth-2" : ""}`}
                    onClick={() => {
                      setFrontId(pTask.id);
                      setCustomReply("");
                    }}
                  >
                    <span style={{ display: "inline-flex", "align-items": "center", gap: "7px", overflow: "hidden" }}>
                      <span class={`status-dot ${pTask.blocked_kind === "quota" ? "quota" : "blocked"}`} />
                      <span style={{ overflow: "hidden", "text-overflow": "ellipsis", "white-space": "nowrap" }}>
                        {pTask.title}
                      </span>
                    </span>
                    <span style={{ color: "var(--text-muted)", "font-size": "11px", "flex-shrink": 0 }}>
                      切到前面
                    </span>
                  </div>
                )}
              </For>
            </div>
          </div>
        );
      }}
    </Show>
  );
}

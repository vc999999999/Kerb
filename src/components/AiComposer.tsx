import { createEffect, createSignal, For, Show } from "solid-js";
import {
  appStore,
  cancelActiveTask,
  clearQueuedFollowUp,
  dispatchNewTask,
  effectiveDispatchProject,
  effectiveProjectAdapter,
  isProjectLive,
  queueTaskFollowUp,
  requestPlanPreview,
  selectTask,
  sendMessageToTask,
  setAppStore,
} from "../store/appStore";
import type { Task } from "../types/protocol";
import { TextSwapButton } from "./ui/TextSwapButton";

const SLASH_ITEMS = [
  { key: "bug", label: "修 Bug", desc: "先复现再最小修复，补回归测试" },
  { key: "feat", label: "写功能", desc: "遵循现有模块边界并自测" },
  { key: "refactor", label: "重构", desc: "保持行为等价，小步快照" },
  { key: "test", label: "补单测", desc: "仅改测试文件" },
  { key: "plan", label: "先拆解复杂需求", desc: "生成多任务计划原地确认" },
];

const TEMPLATE_LABELS: Record<string, string> = {
  bug: "修 Bug",
  feat: "写功能",
  refactor: "重构",
  test: "补单测",
};

export function AiComposer(props: { mode: "new" | "thread"; task?: Task }) {
  const [text, setText] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [inlineErr, setInlineErr] = createSignal<string | null>(null);
  const [slashOpen, setSlashOpen] = createSignal(false);
  let textareaRef: HTMLTextAreaElement | undefined;

  const autoResize = () => {
    if (!textareaRef) return;
    textareaRef.style.height = "auto";
    textareaRef.style.height = `${Math.min(160, textareaRef.scrollHeight)}px`;
  };

  createEffect(() => {
    // Clear inline errors when switching context
    void props.mode;
    void props.task?.id;
    setInlineErr(null);
    setSlashOpen(false);
  });

  const isRunning = () =>
    Boolean(
      props.task &&
        (props.task.state === "running" ||
          props.task.state === "queued" ||
          props.task.state === "reviewing"),
    );

  const queuedText = () =>
    props.task ? appStore.queuedFollowUps[props.task.id] ?? null : null;

  const dispatchProject = () => effectiveDispatchProject();
  const activeAdapter = () => {
    const p = dispatchProject();
    if (!p) return null;
    return {
      name: effectiveProjectAdapter(p.id),
      live: isProjectLive(p.id),
    };
  };

  const applySlash = (key: string) => {
    setSlashOpen(false);
    if (key === "plan") {
      setAppStore("homePlanMode", true);
    } else {
      setAppStore("homeTemplate", key);
    }
    if (text().startsWith("/")) {
      setText(text().replace(/^\/[a-z]*\s*/i, ""));
      autoResize();
    }
    queueMicrotask(() => textareaRef?.focus());
  };

  const handleAction = async () => {
    const trimmed = text().trim();
    if (props.mode === "thread" && props.task) {
      if (isRunning() && !trimmed) {
        await cancelActiveTask(props.task.id);
        return;
      }
      if (!trimmed || busy()) return;
      if (isRunning()) {
        queueTaskFollowUp(props.task.id, trimmed);
        setText("");
        if (textareaRef) textareaRef.style.height = "auto";
        return;
      }
      setBusy(true);
      setInlineErr(null);
      try {
        await sendMessageToTask(props.task.id, trimmed);
        setText("");
        if (textareaRef) textareaRef.style.height = "auto";
      } catch (err) {
        setInlineErr(err instanceof Error ? err.message : String(err));
      } finally {
        setBusy(false);
      }
      return;
    }

    // New conversation mode
    const proj = dispatchProject();
    if (!proj) {
      setInlineErr("请先添加一个本地 Git 仓库");
      return;
    }
    if (!trimmed || busy()) return;
    setBusy(true);
    setInlineErr(null);
    setSlashOpen(false);
    try {
      const tpl = appStore.homeTemplate;
      const body = tpl && !trimmed.startsWith("/") ? `/${tpl} ${trimmed}` : trimmed;
      if (appStore.homePlanMode || trimmed.startsWith("/plan")) {
        const preview = await requestPlanPreview(proj.id, body);
        if (!preview || preview.items.length === 0) {
          throw new Error("未能生成拆解计划，请补充更具体的目标描述");
        }
        setAppStore({
          activePlanSession: {
            projectId: proj.id,
            plan: preview,
            dispatchedTaskIds: null,
          },
          homeTemplate: null,
        });
        setText("");
        if (textareaRef) textareaRef.style.height = "auto";
      } else {
        const created = await dispatchNewTask(body, proj.id);
        setAppStore("homeTemplate", null);
        setText("");
        if (textareaRef) textareaRef.style.height = "auto";
        if (created.length === 1) {
          void selectTask(created[0].id, false);
        } else if (created.length > 1) {
          setAppStore("runningCollapsed", false);
          void selectTask(created[0].id, false);
        }
      }
    } catch (err) {
      setInlineErr(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const buttonText = () => {
    if (busy()) return props.mode === "new" && appStore.homePlanMode ? "拆解中…" : "发送中…";
    if (props.mode === "thread") {
      if (isRunning() && !text().trim()) return "停止";
      if (isRunning()) return "排队";
      return "发送";
    }
    return appStore.homePlanMode ? "拆解" : "发送";
  };

  const buttonLabels = () =>
    props.mode === "thread"
      ? ["发送", "停止", "排队", "发送中…"]
      : ["发送", "拆解", "发送中…", "拆解中…"];

  const disabledNew = () => props.mode === "new" && appStore.projects.length === 0;

  return (
    <div class="ai-composer-wrap">
      <div class="ai-composer-inner">
        <Show when={props.mode === "new" && slashOpen()}>
          <div class="slash-popover" role="menu">
            <For each={SLASH_ITEMS}>
              {(item) => (
                <button
                  type="button"
                  class="menu-item"
                  onClick={() => applySlash(item.key)}
                >
                  <div style={{ display: "flex", "flex-direction": "column", gap: "1px" }}>
                    <span style={{ "font-weight": "500" }}>
                      /{item.key} · {item.label}
                    </span>
                    <span style={{ "font-size": "11px", color: "var(--text-muted)" }}>
                      {item.desc}
                    </span>
                  </div>
                </button>
              )}
            </For>
          </div>
        </Show>

        <div class="ai-composer-box">
          <textarea
            id="agentComposer"
            ref={textareaRef}
            class="ai-composer-textarea"
            rows={1}
            disabled={disabledNew()}
            value={text()}
            onInput={(e) => {
              const v = e.currentTarget.value;
              setText(v);
              setInlineErr(null);
              if (props.mode === "new") {
                setSlashOpen(v === "/");
              }
              autoResize();
            }}
            onKeyDown={(e) => {
              if (e.key === "Escape" && slashOpen()) {
                e.preventDefault();
                setSlashOpen(false);
                return;
              }
              if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
                e.preventDefault();
                void handleAction();
              }
            }}
            placeholder={
              disabledNew()
                ? "请先添加一个本地 Git 仓库以开始对话"
                : props.mode === "new"
                  ? appStore.homePlanMode
                    ? "描述复合需求，Agent 会原地拆解成多个并行线程（Enter 拆解）…"
                    : "告诉 Agent 你想推进什么…（输入 / 可选模板，Shift+Enter 换行）"
                  : isRunning()
                    ? "正在执行中，仍可继续输入补充说明（将自动排队）…"
                    : "直接回复这个 Agent（纠偏、补充、或让它继续改）…"
            }
          />

          <Show when={inlineErr()}>
            <div class="composer-inline-error" role="alert">
              {inlineErr()}
            </div>
          </Show>

          <div class="ai-composer-bar">
            <div class="ai-composer-left">
              <Show when={props.mode === "new"}>
                <Show when={appStore.projects.length > 0}>
                  <select
                    class="composer-select-inline"
                    value={dispatchProject()?.id ?? ""}
                    onChange={(e) => setAppStore("dispatchProjectId", e.currentTarget.value)}
                    title="目标仓库"
                  >
                    <For each={appStore.projects}>
                      {(p) => <option value={p.id}>{p.name}</option>}
                    </For>
                  </select>
                </Show>

                <button
                  type="button"
                  class={`ai-composer-chip ${slashOpen() ? "active" : ""}`}
                  disabled={disabledNew()}
                  onClick={() => setSlashOpen((v) => !v)}
                  title="选择任务模板或拆解"
                >
                  /
                </button>

                <Show when={appStore.homeTemplate}>
                  {(tpl) => (
                    <button
                      type="button"
                      class="ai-composer-chip active"
                      onClick={() => setAppStore("homeTemplate", null)}
                      title="点击取消模板"
                    >
                      <span>{TEMPLATE_LABELS[tpl()] ?? tpl()}</span>
                      <span style={{ opacity: "0.6" }}>×</span>
                    </button>
                  )}
                </Show>

                <button
                  type="button"
                  class={`ai-composer-chip ${appStore.homePlanMode ? "active" : ""}`}
                  disabled={disabledNew()}
                  onClick={() => setAppStore("homePlanMode", (v) => !v)}
                  title="开启后先生成可编辑拆解卡，确认再并行执行"
                >
                  先拆解
                </button>

                <Show when={activeAdapter() && appStore.mode === "live"}>
                  <button
                    type="button"
                    class="ai-composer-chip"
                    onClick={() => setAppStore("settingsModalOpen", true)}
                    title="点击配置默认 CLI"
                  >
                    <span class={`proj-dot ${activeAdapter()!.live ? "live" : ""}`} />
                    <span>{activeAdapter()!.name}</span>
                  </button>
                </Show>
              </Show>

              <Show when={props.mode === "thread" && props.task}>
                {(t) => (
                  <>
                    <span class="ai-composer-chip" style={{ cursor: "default" }}>
                      {t().branch_name}
                    </span>
                    <Show when={queuedText()}>
                      {(q) => (
                        <span class="queued-followup-pill" title={q()}>
                          <span>已排队：{q()}</span>
                          <button
                            type="button"
                            style={{
                              border: "none",
                              background: "transparent",
                              color: "inherit",
                              cursor: "pointer",
                              padding: "0 2px",
                            }}
                            onClick={() => clearQueuedFollowUp(t().id)}
                            title="取消排队"
                          >
                            ×
                          </button>
                        </span>
                      )}
                    </Show>
                  </>
                )}
              </Show>
            </div>

            <TextSwapButton
              text={buttonText()}
              allLabels={buttonLabels()}
              class={
                props.mode === "thread" && isRunning() && !text().trim()
                  ? "danger sm"
                  : "primary sm"
              }
              disabled={
                disabledNew() ||
                busy() ||
                (props.mode === "new" && !text().trim()) ||
                (props.mode === "thread" && !isRunning() && !text().trim())
              }
              onClick={() => void handleAction()}
            />
          </div>
        </div>
      </div>
    </div>
  );
}

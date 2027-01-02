import { errorMessage } from "../utils/errors";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { harnessApi } from "../api/harness";
import { t } from "../i18n";
import {
  appStore,
  closeQuickDispatch,
  effectiveDispatchProject,
  effectiveProjectAdapter,
  isProjectLive,
  setActivePlan,
  setAppStore,
  upsertTask,
} from "../store/appStore";
import { buildDispatchMessage, SLASH_ITEMS } from "../utils/dispatch";
import { createSquadSelection } from "./dna/createSquadSelection";
import { SquadAgentPicker } from "./dna/SquadAgentPicker";
import { AgentIcon, agentDisplayName } from "./ui/AgentIcon";
import { LaunchButton, type LaunchState } from "./ui/LaunchButton";
import { PhIcon } from "./ui/PhIcon";

function templateLabel(key: string): string {
  switch (key) {
    case "bug":
      return t("Bug", "缺陷");
    case "feat":
      return t("Feature", "功能");
    case "refactor":
      return t("Refactor", "重构");
    case "test":
      return t("Tests", "测试");
    default:
      return key;
  }
}

export function QuickDispatchModal() {
  const [text, setText] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const [dispatchState, setDispatchState] = createSignal<LaunchState>("idle");
  const [inlineErr, setInlineErr] = createSignal<string | null>(null);
  const [inlineNotice, setInlineNotice] = createSignal<string | null>(null);
  const [slashOpen, setSlashOpen] = createSignal(false);
  const [wsMenuOpen, setWsMenuOpen] = createSignal(false);
  let textareaRef: HTMLTextAreaElement | undefined;
  let wsWrapRef: HTMLDivElement | undefined;
  let closeTimer: number | undefined;

  const clearCloseTimer = () => {
    if (closeTimer !== undefined) {
      window.clearTimeout(closeTimer);
      closeTimer = undefined;
    }
  };

  onCleanup(clearCloseTimer);

  const autoResize = () => {
    if (!textareaRef) return;
    textareaRef.style.height = "auto";
    textareaRef.style.height = `${Math.min(200, textareaRef.scrollHeight)}px`;
  };

  createEffect(() => {
    if (!wsMenuOpen()) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (target && wsWrapRef && !wsWrapRef.contains(target)) {
        setWsMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        e.stopPropagation();
        setWsMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey, true);
    onCleanup(() => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey, true);
    });
  });

  createEffect(() => {
    if (appStore.quickDispatchOpen) {
      clearCloseTimer();
      setDispatchState("idle");
      setInlineErr(null);
      setInlineNotice(null);
      setSlashOpen(false);
      setWsMenuOpen(false);
      queueMicrotask(() => {
        autoResize();
        textareaRef?.focus();
      });
    } else {
      clearCloseTimer();
    }
  });

  const dispatchProject = effectiveDispatchProject;
  const { pool, handlePoolChange, preferredAdapter } = createSquadSelection(
    () => dispatchProject()?.id,
    () => appStore.quickDispatchOpen,
  );
  const isSquad = () => pool().length > 1;
  const matchedRouteAdapter = createMemo(() => preferredAdapter(text()));
  const effectiveAdapter = () => {
    const pid = dispatchProject()?.id;
    return matchedRouteAdapter() || (pid ? effectiveProjectAdapter(pid) : "opencode");
  };
  const disabledNew = () => appStore.projects.length === 0;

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

  const handleDispatch = async () => {
    const trimmed = text().trim();
    if (busy() || !trimmed) return;

    const proj = dispatchProject();
    if (!proj) {
      setInlineErr("Please add a local folder or Git repo first.");
      return;
    }

    setBusy(true);
    setDispatchState("loading");
    setInlineErr(null);
    setInlineNotice(null);
    setSlashOpen(false);
    try {
      const message = buildDispatchMessage(trimmed, appStore.homeTemplate, appStore.homePlanMode);
      // The selection is ordered: Lead/reviewer first, then the engineers.
      const reply = await harnessApi.dispatchSquad(proj.id, message, pool());
      if (reply.kind === "plan") {
        const { plan } = reply;
        if (!plan.items.length) throw new Error("Plan is empty. Please refine your request.");
        setActivePlan(proj.id, plan);
      } else if (reply.kind === "tasks") {
        if (!reply.tasks.length) throw new Error("No tasks were created.");
        for (const task of reply.tasks) upsertTask(task);
      } else {
        setText("");
        setInlineNotice(reply.text);
        setDispatchState("idle");
        return;
      }
      setText("");
      setAppStore({ homeTemplate: null, homePlanMode: false });
      setDispatchState("done");
      clearCloseTimer();
      closeTimer = window.setTimeout(() => closeQuickDispatch(), 360);
    } catch (err) {
      setDispatchState("idle");
      setInlineErr(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const idleButtonLabel = () => {
    if (isSquad()) return t("Dispatch Squad", "派发小队");
    if (appStore.homePlanMode) return t("Generate Plan", "生成计划");
    return t("Run", "运行");
  };

  return (
    <Show when={appStore.quickDispatchOpen}>
      <div
        class="quick-dispatch-backdrop"
        onClick={(e) => {
          if (e.target === e.currentTarget) closeQuickDispatch();
        }}
      >
        <div class="quick-dispatch-modal" role="dialog" aria-label="Quick Dispatch">
          <div class="quick-dispatch-head">
            <span class="quick-dispatch-title">{t("Quick Dispatch", "快速派发")}</span>
            <span class="quick-dispatch-hint">
              {t("Runs in background · ", "后台静默执行 · ")}
              <span class="kbd">ESC</span>
              {t(" to close", " 关闭")}
            </span>
          </div>

          <Show when={slashOpen()}>
            <div class="quick-slash-list" role="menu">
              <For each={SLASH_ITEMS}>
                {(item) => (
                  <button type="button" class="menu-item" onClick={() => applySlash(item.key)}>
                    <div style={{ display: "flex", "flex-direction": "column", gap: "1px" }}>
                      <span style={{ "font-weight": "500" }}>
                        /{item.key} · {t(item.labelEn, item.labelZh)}
                      </span>
                      <span style={{ "font-size": "11px", color: "var(--text-muted)" }}>
                        {t(item.descEn, item.descZh)}
                      </span>
                    </div>
                  </button>
                )}
              </For>
            </div>
          </Show>

          <textarea
            id="quickDispatchInput"
            ref={textareaRef}
            class="quick-dispatch-textarea"
            rows={2}
            disabled={disabledNew()}
            value={text()}
            onInput={(e) => {
              const v = e.currentTarget.value;
              setText(v);
              setInlineErr(null);
              setSlashOpen(v === "/");
              autoResize();
            }}
            onKeyDown={(e) => {
              if (e.key === "Escape" && slashOpen()) {
                e.preventDefault();
                e.stopPropagation();
                setSlashOpen(false);
                return;
              }
              if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
                e.preventDefault();
                void handleDispatch();
              }
            }}
            placeholder={
              disabledNew()
                ? t("Add a local folder or Git repo first", "请先添加本地目录或 Git 仓库")
                : isSquad() || appStore.homePlanMode
                  ? t("Describe the goal for a plan you can review…", "描述目标，先确认计划再执行…")
                  : t(
                      "Describe a task to run… (type / for templates, @repo to route)",
                      "输入任务描述…（输入 / 选模板，@repo 指定仓库）",
                    )
            }
          />

          <Show when={inlineErr()}>
            <div class="composer-inline-error" role="alert">
              {inlineErr()}
            </div>
          </Show>

          <Show when={inlineNotice()}>
            <div class="composer-inline-notice">{inlineNotice()}</div>
          </Show>

          <SquadAgentPicker
            projectId={dispatchProject()?.id}
            selected={pool()}
            onChange={handlePoolChange}
            compact
          />

          <div class="ai-composer-bar">
            <div class="ai-composer-left">
              <Show when={dispatchProject()}>
                {(proj) => (
                  <div class="dispatch-ws-wrap" ref={wsWrapRef}>
                    <button
                      type="button"
                      class={`dispatch-ws-chip ${wsMenuOpen() ? "active" : ""}`}
                      onClick={() => {
                        if (appStore.projects.length > 1) {
                          setWsMenuOpen((v) => !v);
                        } else if (appStore.mode === "live") {
                          closeQuickDispatch();
                          setAppStore("repoModalOpen", true);
                        }
                      }}
                      title={
                        appStore.projects.length > 1
                          ? "Switch target workspace"
                          : appStore.mode === "live"
                            ? `${proj().repo_path} (click to manage folders)`
                            : proj().repo_path
                      }
                    >
                      <span class={`proj-dot ${isProjectLive(proj().id) ? "live" : ""}`} />
                      <span class="dispatch-ws-name">{proj().name}</span>
                      <Show when={appStore.projects.length > 1}>
                        <span class="ambient-caret">▾</span>
                      </Show>
                    </button>

                    <Show when={wsMenuOpen() && appStore.projects.length > 1}>
                      <div class="dispatch-ws-menu" role="menu">
                        <For each={appStore.projects}>
                          {(p) => (
                            <button
                              type="button"
                              class={`menu-item ${proj().id === p.id ? "selected" : ""}`}
                              onClick={() => {
                                setAppStore("dispatchProjectId", p.id);
                                setWsMenuOpen(false);
                              }}
                            >
                              <span class="ambient-menu-name">
                                <span class={`proj-dot ${isProjectLive(p.id) ? "live" : ""}`} />
                                <span>{p.name}</span>
                              </span>
                            </button>
                          )}
                        </For>
                        <Show when={appStore.mode === "live"}>
                          <div class="menu-sep" />
                          <button
                            type="button"
                            class="menu-item"
                            onClick={() => {
                              setWsMenuOpen(false);
                              closeQuickDispatch();
                              setAppStore("repoModalOpen", true);
                            }}
                          >
                            <span>{t("Manage Folders…", "管理目录…")}</span>
                          </button>
                        </Show>
                      </div>
                    </Show>
                  </div>
                )}
              </Show>

              <Show when={!isSquad()}>
                <span class="dispatch-agent-pill" title="Active Agent CLI">
                  <AgentIcon kind={effectiveAdapter()} size={12.5} />
                  <span>
                    {matchedRouteAdapter()
                      ? `${t("Auto", "自动")} · ${agentDisplayName(effectiveAdapter())}`
                      : agentDisplayName(effectiveAdapter())}
                  </span>
                </span>
              </Show>

              <button
                type="button"
                class={`ai-composer-chip ${slashOpen() ? "active" : ""}`}
                disabled={disabledNew()}
                onClick={() => setSlashOpen((v) => !v)}
                title="Templates"
              >
                <PhIcon name="terminal" size={13.5} class="ph-anim-tilt" />
              </button>

              <Show when={appStore.homeTemplate}>
                {(tpl) => (
                  <button
                    type="button"
                    class="ai-composer-chip active"
                    onClick={() => setAppStore("homeTemplate", null)}
                    title="Clear template"
                  >
                    <span>{templateLabel(tpl())}</span>
                    <span style={{ opacity: "0.6" }}>×</span>
                  </button>
                )}
              </Show>

              <button
                type="button"
                class={`ai-composer-chip ${isSquad() || appStore.homePlanMode ? "active" : ""}`}
                disabled={disabledNew() || isSquad()}
                onClick={() => setAppStore("homePlanMode", (v) => !v)}
                title={t("Review the plan before work starts", "开工前先确认计划")}
              >
                <span class="chip-led" aria-hidden="true" />
                <PhIcon name="git-branch" size={13} class="ph-anim-nudge" />
                <span>{t("Plan", "先出计划")}</span>
              </button>
            </div>

            <LaunchButton
              variant="launch"
              size="sm"
              state={dispatchState()}
              squadCount={pool().length}
              label={idleButtonLabel()}
              loadingLabels={
                isSquad()
                  ? [t("Starting Lead…", "正在启动带队 Agent…")]
                  : appStore.homePlanMode
                    ? [t("Drafting plan…", "正在拟定计划…")]
                    : [t("Booting agent…", "唤醒 Agent…"), t("Preparing slot…", "准备槽位…")]
              }
              doneLabel={t("Dispatched", "已派发")}
              disabled={disabledNew() || !text().trim()}
              onClick={() => void handleDispatch()}
            />
          </div>
        </div>
      </div>
    </Show>
  );
}

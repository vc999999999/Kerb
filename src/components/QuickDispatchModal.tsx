import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import {
  classifyPromptScope,
  harnessApi,
  loadSquadPool,
  saveSquadPool,
} from "../api/harness";
import { t } from "../i18n";
import {
  appStore,
  bumpRunningPulse,
  closeQuickDispatch,
  effectiveDispatchProject,
  isProjectLive,
  setActivePlan,
  setAppStore,
} from "../store/appStore";
import type { AdapterKind, HarnessRule } from "../types/extensions";
import type { PlanPreviewPayload, Task } from "../types/protocol";
import { availableAdaptersForProject, SquadAgentPicker } from "./dna/SquadAgentPicker";
import { AgentIcon, agentDisplayName } from "./ui/AgentIcon";
import { LaunchButton, type LaunchState } from "./ui/LaunchButton";
import { PhIcon } from "./ui/PhIcon";

const SLASH_ITEMS = [
  { key: "bug", labelEn: "Bug Fix", labelZh: "修 Bug", descEn: "Reproduce, apply minimal fix, add regression test", descZh: "复现问题、最小化修复并补回归测试" },
  { key: "feat", labelEn: "Feature", labelZh: "新功能", descEn: "Follow module boundaries and self-test", descZh: "遵循模块边界并完成自测" },
  { key: "refactor", labelEn: "Refactor", labelZh: "重构", descEn: "Keep behavior equivalent in small steps", descZh: "小步重构并保持行为等价" },
  { key: "test", labelEn: "Tests", labelZh: "补测试", descEn: "Add or update unit tests only", descZh: "仅新增或更新单元测试" },
  { key: "plan", labelEn: "Plan First", labelZh: "先出计划", descEn: "Generate a reviewable multi-task plan before running", descZh: "执行前先生成可审核的多任务计划" },
];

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
  const [routeRules, setRouteRules] = createSignal<HarnessRule[]>([]);
  const [pool, setPool] = createSignal<AdapterKind[]>([]);
  let textareaRef: HTMLTextAreaElement | undefined;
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

  createEffect(() => {
    const pid = dispatchProject()?.id;
    if (!appStore.quickDispatchOpen || !pid) return;
    const avail = availableAdaptersForProject(pid);
    setPool((cur) => {
      const kept = (cur.length > 0 ? cur : loadSquadPool(pid)).filter((k) => avail.includes(k));
      return kept.length > 0 ? kept : [avail[0]];
    });
  });

  createEffect(() => {
    const pid = dispatchProject()?.id;
    if (appStore.quickDispatchOpen && pid) {
      void harnessApi
        .getDna(pid)
        .then((s) => setRouteRules(s.rules.filter((r) => r.kind === "route_pref" && r.enabled)))
        .catch(() => setRouteRules([]));
    }
  });

  const handlePoolChange = (next: AdapterKind[]) => {
    setPool(next);
    const pid = dispatchProject()?.id;
    if (pid) saveSquadPool(pid, next);
  };

  const matchedRouteAdapter = createMemo(() => {
    const rules = routeRules();
    if (!rules.length) return null;
    const scope = classifyPromptScope(text());
    return (
      rules.find((r) => r.pattern === scope)?.value ??
      rules.find((r) => r.pattern === "general")?.value ??
      null
    );
  });

  const dispatchProject = () => effectiveDispatchProject();
  const effectiveAdapter = () =>
    matchedRouteAdapter() ||
    dispatchProject()?.adapter_override?.trim() ||
    appStore.globalSettings?.default_adapter ||
    "opencode";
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
      const tpl = appStore.homeTemplate;
      const body = tpl && !trimmed.startsWith("/") ? `/${tpl} ${trimmed}` : trimmed;
      const message =
        appStore.homePlanMode && !/^\/plan(?:\s|:|：)/.test(body)
          ? `/plan ${body}`
          : body;

      const reply = await harnessApi.dispatchSquad(proj.id, message, pool());
      if (reply.kind === "plan") {
        const plan = reply.plan as PlanPreviewPayload;
        if (!plan.items.length) throw new Error("Plan is empty. Please refine your request.");
        setActivePlan(proj.id, plan);
        setText("");
        setAppStore("homeTemplate", null);
        setAppStore("homePlanMode", false);
        setDispatchState("done");
        clearCloseTimer();
        closeTimer = window.setTimeout(() => closeQuickDispatch(), 360);
      } else if (reply.kind === "tasks") {
        const tasks = reply.tasks as Task[];
        if (!tasks.length) throw new Error("No tasks were created.");
        setText("");
        setAppStore("homeTemplate", null);
        bumpRunningPulse();
        setDispatchState("done");
        clearCloseTimer();
        closeTimer = window.setTimeout(() => closeQuickDispatch(), 360);
      } else {
        setText("");
        setInlineNotice(reply.text);
        setDispatchState("idle");
      }
    } catch (err) {
      setDispatchState("idle");
      setInlineErr(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const idleButtonLabel = () => {
    if (appStore.homePlanMode) return t("Generate Plan", "生成计划");
    return pool().length >= 2 ? t("Dispatch Squad", "派发小队") : t("Run", "运行");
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
              {t("Runs in background · ", "后台静默执行 · ")}<span class="kbd">ESC</span>{t(" to close", " 关闭")}
            </span>
          </div>

          <Show when={slashOpen()}>
            <div class="quick-slash-list" role="menu">
              <For each={SLASH_ITEMS}>
                {(item) => (
                  <button
                    type="button"
                    class="menu-item"
                    onClick={() => applySlash(item.key)}
                  >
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
                : appStore.homePlanMode
                  ? t("Describe a goal to split into parallel tasks…", "描述目标，自动拆分为并行任务…")
                  : t("Describe a task to run… (type / for templates, @repo to route)", "输入任务描述…（输入 / 选模板，@repo 指定仓库）")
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
                  <div class="dispatch-ws-wrap">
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

              <span class="dispatch-agent-pill" title="Active Agent CLI">
                <AgentIcon kind={effectiveAdapter()} size={12.5} />
                <span>
                  {matchedRouteAdapter()
                    ? `${t("Auto", "自动")} · ${agentDisplayName(effectiveAdapter())}`
                    : agentDisplayName(effectiveAdapter())}
                </span>
              </span>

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
                class={`ai-composer-chip ${appStore.homePlanMode ? "active" : ""}`}
                disabled={disabledNew()}
                onClick={() => setAppStore("homePlanMode", (v) => !v)}
                title={t("Split into a reviewable plan before running", "执行前先拆分为可审核的计划")}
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
                appStore.homePlanMode
                  ? [
                      t("Drafting plan…", "正在拟定计划…"),
                      t("Splitting subtasks…", "拆分并行子任务…"),
                    ]
                  : pool().length >= 2
                    ? [
                        t("Assembling squad…", "集结小队…"),
                        t("Assigning slots…", "分配槽位…"),
                      ]
                    : [
                        t("Booting agent…", "唤醒 Agent…"),
                        t("Preparing slot…", "准备槽位…"),
                      ]
              }
              doneLabel={appStore.homePlanMode ? t("Plan Ready", "计划已生成") : t("Dispatched", "已派发")}
              disabled={disabledNew() || !text().trim()}
              onClick={() => void handleDispatch()}
            />
          </div>
        </div>
      </div>
    </Show>
  );
}

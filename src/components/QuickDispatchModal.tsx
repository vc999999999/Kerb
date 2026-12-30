import { createEffect, createSignal, For, Show } from "solid-js";
import { t } from "../i18n";
import {
  appStore,
  bumpRunningPulse,
  closeQuickDispatch,
  dispatchNewTask,
  effectiveDispatchProject,
  isProjectLive,
  setActivePlan,
  setAppStore,
} from "../store/appStore";
import { AgentIcon, agentDisplayName } from "./ui/AgentIcon";
import { TextSwapButton } from "./ui/TextSwapButton";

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
  const [inlineErr, setInlineErr] = createSignal<string | null>(null);
  const [inlineNotice, setInlineNotice] = createSignal<string | null>(null);
  const [slashOpen, setSlashOpen] = createSignal(false);
  const [wsMenuOpen, setWsMenuOpen] = createSignal(false);
  let textareaRef: HTMLTextAreaElement | undefined;

  const autoResize = () => {
    if (!textareaRef) return;
    textareaRef.style.height = "auto";
    textareaRef.style.height = `${Math.min(200, textareaRef.scrollHeight)}px`;
  };

  createEffect(() => {
    if (appStore.quickDispatchOpen) {
      setInlineErr(null);
      setInlineNotice(null);
      setSlashOpen(false);
      setWsMenuOpen(false);
      queueMicrotask(() => {
        autoResize();
        textareaRef?.focus();
      });
    }
  });

  const dispatchProject = () => effectiveDispatchProject();
  const effectiveAdapter = () =>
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

      const reply = await dispatchNewTask(message, proj.id);
      if (reply.kind === "plan") {
        if (!reply.plan.items.length) throw new Error("Plan is empty. Please refine your request.");
        setActivePlan(proj.id, reply.plan);
        setText("");
        setAppStore("homeTemplate", null);
        setAppStore("homePlanMode", false);
        closeQuickDispatch();
      } else if (reply.kind === "tasks") {
        if (!reply.tasks.length) throw new Error("No tasks were created.");
        setText("");
        setAppStore("homeTemplate", null);
        bumpRunningPulse();
        closeQuickDispatch();
      } else {
        setText("");
        setInlineNotice(reply.text);
      }
    } catch (err) {
      setInlineErr(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const buttonText = () => {
    if (busy()) return appStore.homePlanMode ? t("Planning…", "规划中…") : t("Starting…", "启动中…");
    return appStore.homePlanMode ? t("Generate Plan", "生成计划") : t("Run", "运行");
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
                <span>{agentDisplayName(effectiveAdapter())}</span>
              </span>

              <button
                type="button"
                class={`ai-composer-chip ${slashOpen() ? "active" : ""}`}
                disabled={disabledNew()}
                onClick={() => setSlashOpen((v) => !v)}
                title="Templates"
              >
                /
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
                {t("Plan", "先出计划")}
              </button>
            </div>

            <TextSwapButton
              text={buttonText()}
              allLabels={[
                t("Run", "运行"),
                t("Generate Plan", "生成计划"),
                t("Starting…", "启动中…"),
                t("Planning…", "规划中…"),
              ]}
              class="primary sm"
              disabled={disabledNew() || busy() || !text().trim()}
              onClick={() => void handleDispatch()}
            />
          </div>
        </div>
      </div>
    </Show>
  );
}

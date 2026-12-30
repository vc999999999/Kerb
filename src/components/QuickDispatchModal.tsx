import { createEffect, createSignal, For, Show } from "solid-js";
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
  { key: "bug", label: "Bug Fix", desc: "Reproduce, apply minimal fix, add regression test" },
  { key: "feat", label: "Feature", desc: "Follow module boundaries and self-test" },
  { key: "refactor", label: "Refactor", desc: "Keep behavior equivalent in small steps" },
  { key: "test", label: "Tests", desc: "Add or update unit tests only" },
  { key: "plan", label: "Plan First", desc: "Generate a reviewable multi-task plan before running" },
];

const TEMPLATE_LABELS: Record<string, string> = {
  bug: "Bug",
  feat: "Feature",
  refactor: "Refactor",
  test: "Tests",
};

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
    if (busy()) return appStore.homePlanMode ? "Planning…" : "Starting…";
    return appStore.homePlanMode ? "Generate Plan" : "Run";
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
            <span class="quick-dispatch-title">Quick Dispatch</span>
            <span class="quick-dispatch-hint">
              Runs in background · <span class="kbd">ESC</span> to close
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
                ? "Add a local folder or Git repo first"
                : appStore.homePlanMode
                  ? "Describe a goal to split into parallel tasks…"
                  : "Describe a task to run… (type / for templates, @repo to route)"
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
                            <span>Manage Folders…</span>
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
                title="Split into a reviewable plan before running"
              >
                Plan
              </button>
            </div>

            <TextSwapButton
              text={buttonText()}
              allLabels={["Run", "Generate Plan", "Starting…", "Planning…"]}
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

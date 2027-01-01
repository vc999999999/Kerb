import { errorMessage } from "../utils/errors";
import { AlertTriangle, Check, Layers } from "lucide-solid";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { PhIcon } from "./ui/PhIcon";
import { harnessApi, openHarnessDnaModal } from "../api/harness";
import { t } from "../i18n";
import {
  appStore,
  effectiveDispatchProject,
  isProjectLive,
  runningTasks,
  setActivePlan,
  setAppStore,
  toggleExpandCard,
  upsertTask,
} from "../store/appStore";
import { buildDispatchMessage, SLASH_ITEMS } from "../utils/dispatch";
import { createSquadSelection } from "./dna/createSquadSelection";
import { SquadAgentPicker } from "./dna/SquadAgentPicker";
import { agentDisplayName } from "./ui/AgentIcon";
import { LaunchButton, type LaunchState } from "./ui/LaunchButton";

export function SquadCommandDeck() {
  const [text, setText] = createSignal("");
  const [launchState, setLaunchState] = createSignal<LaunchState>("idle");
  const [errMsg, setErrMsg] = createSignal<string | null>(null);
  const [noticeMsg, setNoticeMsg] = createSignal<string | null>(null);
  const [slashOpen, setSlashOpen] = createSignal(false);
  const [planMode, setPlanMode] = createSignal(false);
  const [tpl, setTpl] = createSignal<string | null>(null);
  let textareaRef: HTMLTextAreaElement | undefined;
  let resetTimer: number | undefined;

  onCleanup(() => {
    if (resetTimer !== undefined) window.clearTimeout(resetTimer);
  });

  createEffect(() => {
    // The header's "New Task" button asks for focus through the store; the deck owns its own DOM.
    if (appStore.composerFocusRevision === 0) return;
    queueMicrotask(() => textareaRef?.focus());
  });

  const targetProject = effectiveDispatchProject;
  const { pool, handlePoolChange, preferredAdapter } = createSquadSelection(
    () => targetProject()?.id,
  );
  const isSquadMode = () => pool().length >= 2;
  const matchedAgent = createMemo(() => {
    if (!isSquadMode()) return null;
    const preferred = preferredAdapter(text());
    return pool().find((adapter) => adapter === preferred) ?? null;
  });

  const runCount = () => runningTasks().length;
  const slotCap = () => Math.max(4, runCount());

  const recentTransitions = createMemo(() => {
    const pid = targetProject()?.id;
    return [...appStore.coordinatorEvents]
      .reverse()
      .filter((ev) => {
        if (pid && appStore.activeProjectId !== "all" && ev.project_id !== pid) return false;
        const p = ev.payload as Record<string, unknown> | null;
        return p?.role === "transition" && typeof p.target_task_id === "string";
      })
      .slice(0, 4);
  });

  const autoResize = () => {
    if (!textareaRef) return;
    textareaRef.style.height = "auto";
    textareaRef.style.height = `${Math.min(180, Math.max(76, textareaRef.scrollHeight))}px`;
  };

  const handleSubmit = async () => {
    const trimmed = text().trim();
    const proj = targetProject();
    if (launchState() === "loading" || !trimmed || !proj) return;

    if (resetTimer !== undefined) {
      window.clearTimeout(resetTimer);
      resetTimer = undefined;
    }
    setLaunchState("loading");
    setErrMsg(null);
    setNoticeMsg(null);
    setSlashOpen(false);
    try {
      const message = buildDispatchMessage(trimmed, tpl(), planMode());
      const reply = await harnessApi.dispatchSquad(proj.id, message, pool());
      if (reply.kind === "plan") {
        setActivePlan(proj.id, reply.plan);
        setText("");
        setTpl(null);
        setPlanMode(false);
        autoResize();
      } else if (reply.kind === "tasks") {
        setText("");
        setTpl(null);
        autoResize();
        for (const task of reply.tasks ?? []) {
          upsertTask(task);
        }
      } else {
        setText("");
        setNoticeMsg(reply.text);
        autoResize();
      }
      setLaunchState("done");
      resetTimer = window.setTimeout(() => setLaunchState("idle"), 950);
    } catch (err) {
      setErrMsg(errorMessage(err));
      setLaunchState("idle");
    }
  };

  return (
    <div class="inspector-empty squad-deck">
      <div class="squad-deck-inner">
        {/* 1. Compact Header */}
        <div class="squad-deck-head">
          <div class="squad-deck-title-row">
            <Show when={targetProject()}>
              {(proj) => (
                <div class="squad-target-wrap">
                  <span class={`proj-dot ${isProjectLive(proj().id) ? "live" : ""}`} />
                  <Show
                    when={appStore.projects.length > 1 && appStore.activeProjectId === "all"}
                    fallback={<span class="squad-target-name">{proj().name}</span>}
                  >
                    <select
                      class="squad-target-select"
                      value={proj().id}
                      onChange={(e) => setAppStore("dispatchProjectId", e.currentTarget.value)}
                      aria-label={t("Target workspace", "目标工作区")}
                    >
                      <For each={appStore.projects}>
                        {(p) => <option value={p.id}>{p.name}</option>}
                      </For>
                    </select>
                  </Show>
                  <button
                    type="button"
                    class="repo-popover-dna mono"
                    onClick={() => openHarnessDnaModal(proj().id)}
                    title={t("Open Harness DNA", "打开 Harness DNA")}
                  >
                    <PhIcon name="dna" size={13} class="ph-anim-twinkle" />
                    <span>DNA</span>
                  </button>
                </div>
              )}
            </Show>
            <span class="squad-slot-summary mono">
              {runCount()}/{slotCap()} {t("active", "运行中")}
            </span>
          </div>
          <p class="squad-deck-sub">
            {isSquadMode()
              ? t(
                  "Pick your squad below. Give one goal — Lead splits it across worktrees.",
                  "勾选参战小队，只给一个目标，由总指挥自动拆分并派发。",
                )
              : t(
                  "Solo dispatch. Select 2+ agents to let Lead split and route automatically.",
                  "单兵直派；勾选 2 个以上 Agent 自动切换为小队协作模式。",
                )}
          </p>
        </div>

        {/* 2. Multi-Select Squad Agent Pool */}
        <SquadAgentPicker
          projectId={targetProject()?.id}
          selected={pool()}
          onChange={handlePoolChange}
        />

        {/* 3. Always-Ready Command Input */}
        <div class="squad-composer">
          <Show when={slashOpen()}>
            <div class="squad-slash-row" role="menu">
              <For each={SLASH_ITEMS}>
                {(it) => (
                  <button
                    type="button"
                    class="ai-composer-chip"
                    onClick={() => {
                      setSlashOpen(false);
                      if (it.key === "plan") setPlanMode(true);
                      else setTpl(it.key);
                      if (text().startsWith("/")) setText(text().replace(/^\/[a-z]*\s*/i, ""));
                      queueMicrotask(() => textareaRef?.focus());
                    }}
                  >
                    /{it.key} {t(it.labelEn, it.labelZh)}
                  </button>
                )}
              </For>
            </div>
          </Show>

          <textarea
            ref={textareaRef}
            class="squad-textarea"
            rows={3}
            value={text()}
            onInput={(e) => {
              const v = e.currentTarget.value;
              setText(v);
              setErrMsg(null);
              setSlashOpen(v === "/");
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
                void handleSubmit();
              }
            }}
            placeholder={
              isSquadMode()
                ? t(
                    "Describe a goal for the squad… (Lead plans & assigns specialists)",
                    "给小队一个目标…（总指挥会自动拆解并按擅长范围分配）",
                  )
                : t(
                    "Describe a task to run… (/ for templates)",
                    "描述要执行的任务…（输入 / 选模板）",
                  )
            }
          />

          <div class="squad-composer-bar">
            <div class="ai-composer-left">
              <button
                type="button"
                class={`ai-composer-chip slash-chip ${slashOpen() ? "active" : ""}`}
                onClick={() => setSlashOpen((v) => !v)}
                title={t("Templates", "模板")}
              >
                <PhIcon name="terminal" size={13.5} class="ph-anim-tilt" />
                <span>{t("Templates", "模板")}</span>
              </button>
              <Show when={tpl()}>
                {(activeTpl) => (
                  <button
                    type="button"
                    class="ai-composer-chip active"
                    onClick={() => setTpl(null)}
                  >
                    /{activeTpl()} ×
                  </button>
                )}
              </Show>
              <button
                type="button"
                class={`ai-composer-chip ${planMode() ? "active" : ""}`}
                onClick={() => setPlanMode((v) => !v)}
              >
                <span class="chip-led" aria-hidden="true" />
                <PhIcon name="git-branch" size={13} class="ph-anim-nudge" />
                <span>{t("Plan", "先出计划")}</span>
              </button>
              <Show when={matchedAgent()}>
                {(ag) => (
                  <span class="squad-route-badge mono">
                    <PhIcon name="sparkle" size={12} />
                    <span>
                      {t("DNA", "DNA")} → {agentDisplayName(ag())}
                    </span>
                  </span>
                )}
              </Show>
            </div>

            <LaunchButton
              state={launchState()}
              squadCount={pool().length}
              label={isSquadMode() ? t("Deploy Squad", "派发小队") : t("Dispatch", "派发")}
              loadingLabels={
                isSquadMode()
                  ? [t("Lead planning…", "总指挥拆解中…"), t("Assigning slots…", "分配槽位…")]
                  : [t("Launching…", "启动中…"), t("Preparing worktree…", "准备工作区…")]
              }
              doneLabel={
                isSquadMode() ? t("Squad Deployed", "小队已出动") : t("Dispatched", "已派发")
              }
              disabled={!targetProject() || (launchState() === "idle" && !text().trim())}
              onClick={() => void handleSubmit()}
            />
          </div>
        </div>

        <Show when={errMsg()}>
          <div class="composer-inline-error" role="alert">
            {errMsg()}
          </div>
        </Show>
        <Show when={noticeMsg()}>
          <div class="composer-inline-notice">{noticeMsg()}</div>
        </Show>

        {/* 4. Quiet Recent Transitions (max 4, only Blocked / Failed / Done) */}
        <Show when={recentTransitions().length > 0}>
          <div class="squad-feed">
            <div class="squad-feed-head">{t("Recent Outcomes", "最近动态")}</div>
            <div class="squad-feed-list">
              <For each={recentTransitions()}>
                {(ev) => {
                  const p = ev.payload as Record<string, unknown>;
                  const kind = String(p.transition ?? "done");
                  const tid = String(p.target_task_id ?? "");
                  const title = String(p.target_task_title ?? "Task");
                  const summary = String(p.summary ?? "");
                  return (
                    <button
                      type="button"
                      class="squad-feed-row"
                      onClick={() => tid && toggleExpandCard(`task:${tid}`)}
                    >
                      <span class={`squad-feed-icon ${kind}`}>
                        <Show
                          when={kind === "done"}
                          fallback={
                            <Show
                              when={kind === "failed" || kind === "blocked"}
                              fallback={<Layers size={11.5} strokeWidth={2} />}
                            >
                              <AlertTriangle size={11.5} strokeWidth={2} />
                            </Show>
                          }
                        >
                          <Check size={11.5} strokeWidth={2.2} />
                        </Show>
                      </span>
                      <span class="squad-feed-title">{title}</span>
                      <span class="squad-feed-sum">{summary}</span>
                    </button>
                  );
                }}
              </For>
            </div>
          </div>
        </Show>

        <div class="squad-deck-hints">
          <span>
            <span class="kbd">↑</span> <span class="kbd">↓</span> {t("inspect", "查看任务")}
          </span>
          <span>·</span>
          <span>
            <span class="kbd">⌘N</span> {t("quick modal", "快捷弹窗")}
          </span>
        </div>
      </div>
    </div>
  );
}

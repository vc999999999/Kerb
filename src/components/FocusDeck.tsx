import {
  ArrowRight,
  ChevronLeft,
  ChevronRight,
  X,
} from "lucide-solid";
import { PhIcon } from "./ui/PhIcon";
import { createEffect, createMemo, createSignal, For, Match, onCleanup, Show, Switch } from "solid-js";
import {
  allCapsules,
  appStore,
  collapseExpandedCard,
  cycleExpandedCard,
  decisionTasks,
  ensureTaskDetail,
  expandedCapsule,
  getLatestAcceptance,
  getLatestConflictFiles,
  getUnresolvedDecision,
  openQuickDispatch,
  pendingPlanCount,
  quickInitWorkspace,
  readyTasks,
  runningTasks,
  setAppStore,
  taskMilestones,
  toggleExpandCard,
  type CapsuleItem,
} from "../store/appStore";
import { t } from "../i18n";
import { harnessApi, onHarnessDnaChanged, openHarnessDnaModal } from "../api/harness";
import type { HarnessProposal } from "../types/extensions";
import { formatMB, type Task } from "../types/protocol";
import { AcceptanceFocusCard } from "./deck/AcceptanceFocusCard";
import { DecisionFocusCard } from "./deck/DecisionFocusCard";
import { PlanFocusCard } from "./deck/PlanFocusCard";
import { RunningFocusCard } from "./deck/RunningFocusCard";
import { AgentIcon, agentDisplayName } from "./ui/AgentIcon";
import { DotMatrix } from "./ui/DotMatrix";
import { LaunchButton } from "./ui/LaunchButton";
import { SquadCommandDeck } from "./SquadCommandDeck";

function formatElapsed(iso: string, nowMs: number): string {
  const start = Date.parse(iso);
  if (Number.isNaN(start)) return "0s";
  const secs = Math.max(0, Math.floor((nowMs - start) / 1000));
  if (secs < 60) return `${secs}s`;
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  return `${mins}m ${rem}s`;
}

function slotCode(idx: number): string {
  return `S${String(idx + 1).padStart(2, "0")}`;
}

function actorShortLabel(title: string): string {
  const trimmed = title.trim();
  if (trimmed.length <= 12) return trimmed;
  return trimmed.slice(0, 11) + "…";
}

function decisionKindTag(task: Task): string {
  const conflicts = getLatestConflictFiles(task.id);
  if (task.stage.includes("冲突") || conflicts.length > 0) return "CONFLICT";
  const dec = getUnresolvedDecision(task.id);
  const kind = dec?.kind ?? task.blocked_kind;
  if (kind === "quota") return "QUOTA";
  if (kind === "permission") return "APPROVAL";
  if (kind === "question") return "QUESTION";
  if (task.stage.includes("重启中断")) return "INTERRUPTED";
  return "ERROR";
}

function decisionShortBadge(task: Task): string {
  const tag = decisionKindTag(task);
  if (tag === "APPROVAL") return "PERM";
  if (tag === "CONFLICT") return "CONF";
  if (tag === "INTERRUPTED") return "STOP";
  if (tag === "QUESTION") return "ASK";
  if (tag === "ERROR") return "ERR";
  return tag;
}

function capsuleTone(item: CapsuleItem): "peach" | "honey" | "orchid" | "cobalt" | "jade" {
  if (item.kind === "plan") return "orchid";
  if (item.kind === "acceptance") return "cobalt";
  if (item.kind === "running") return "jade";
  return item.task.blocked_kind === "quota" ? "honey" : "peach";
}

function capsuleKindMeta(item: CapsuleItem): string {
  if (item.kind === "plan") {
    return t(
      `PLAN · ${item.plan.items.length} TASKS`,
      `计划 · ${item.plan.items.length} 个任务`,
    );
  }
  if (item.kind === "acceptance") {
    const acc = getLatestAcceptance(item.task.id);
    if (acc?.test_status === "passed") return t("READY · TESTS PASSED", "待验收 · 测试通过");
    if (acc?.test_status === "failed") return t("READY · TESTS FAILED", "待验收 · 测试失败");
    return t("READY TO ACCEPT", "待验收");
  }
  if (item.kind === "running") {
    return item.task.state === "reviewing"
      ? t("REVIEWING", "评审中")
      : t("RUNNING", "运行中");
  }
  return `${t("DECISION", "待决策")} · ${decisionKindTag(item.task)}`;
}

function capsuleTitle(item: CapsuleItem): string {
  return item.kind === "plan" ? item.plan.original_prompt : item.task.title;
}

export function FocusDeck() {
  const [quickInitializing, setQuickInitializing] = createSignal(false);
  const [quickInitError, setQuickInitError] = createSignal<string | null>(null);
  const [nowMs, setNowMs] = createSignal(Date.now());
  const [dnaProposals, setDnaProposals] = createSignal<HarnessProposal[]>([]);
  const [dnaBusyId, setDnaBusyId] = createSignal<string | null>(null);
  const [dnaDoneId, setDnaDoneId] = createSignal<string | null>(null);

  const loadDnaProposals = async () => {
    try {
      const list = await harnessApi.listProposals(appStore.activeProjectId);
      setDnaProposals(list);
    } catch {
      setDnaProposals([]);
    }
  };

  createEffect(() => {
    void appStore.activeProjectId;
    void decisionCount();
    void readies().length;
    void loadDnaProposals();
  });

  createEffect(() => {
    onCleanup(onHarnessDnaChanged(() => void loadDnaProposals()));
  });

  const handleProposalAction = async (id: string, adopt: boolean) => {
    setDnaBusyId(id);
    try {
      await harnessApi.resolveProposal(id, adopt);
      if (adopt) {
        setDnaDoneId(id);
        await new Promise((r) => window.setTimeout(r, 420));
        setDnaDoneId(null);
      }
      await loadDnaProposals();
    } catch {
      // Keep quiet on non-fatal errors; full error shown in DNA modal
    } finally {
      setDnaBusyId(null);
    }
  };

  const decisions = () => decisionTasks();
  const readies = () => readyTasks();
  const runnings = () => runningTasks();

  const pendingPlan = () => {
    const s = appStore.activePlanSession;
    if (!s || s.dispatchedTaskIds) return null;
    if (appStore.activeProjectId !== "all" && s.projectId !== appStore.activeProjectId) {
      return null;
    }
    return s;
  };

  const decisionCount = () => decisions().length + pendingPlanCount();
  const totalCount = () => decisionCount() + readies().length + runnings().length;
  const slotCapacity = createMemo(() => Math.max(4, runnings().length));

  const slotList = createMemo(() => {
    const r = runnings();
    return Array.from({ length: slotCapacity() }, (_, i) => ({
      code: slotCode(i),
      task: r[i] ?? null,
    }));
  });

  const activeItem = () => expandedCapsule();

  const activeRunningSlot = createMemo(() => {
    const item = activeItem();
    if (!item || item.kind !== "running") return null;
    const idx = runnings().findIndex((t) => t.id === item.task.id);
    if (idx === -1) return null;
    return slotCode(idx);
  });

  const activeIndexText = createMemo(() => {
    const list = allCapsules();
    const cur = appStore.expandedCardId;
    const idx = list.findIndex((c) => c.id === cur);
    if (idx === -1) return "";
    return `${idx + 1} / ${list.length}`;
  });

  createEffect(() => {
    for (const t of decisions()) {
      if (!appStore.taskDetails[t.id]) void ensureTaskDetail(t.id);
    }
    for (const t of readies()) {
      if (!appStore.taskDetails[t.id]) void ensureTaskDetail(t.id);
    }
    const item = activeItem();
    if (item && item.kind !== "plan" && !appStore.taskDetails[item.task.id]) {
      void ensureTaskDetail(item.task.id);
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
    <main class={`fleet-stage ${totalCount() === 0 ? "empty" : ""}`}>
      <Show
        when={!(appStore.mode === "live" && appStore.projects.length === 0)}
        fallback={
          <div class="empty-card focus-onboarding">
            <h1 class="empty-title">{t("Welcome to Kerb", "欢迎使用 Kerb")}</h1>
            <p class="empty-desc">
              {t(
                "Create a default workspace automatically, or pick any local folder or Git repository.",
                "自动创建默认工作区，或选择任意本地目录 / Git 仓库。",
              )}
            </p>
            <Show when={quickInitError()}>
              <div class="composer-inline-error" role="alert">
                {quickInitError()}
              </div>
            </Show>
            <div class="card-actions">
              <LaunchButton
                variant="launch"
                size="md"
                state={quickInitializing() ? "loading" : "idle"}
                label={t("Quick Start", "快速开始")}
                loadingLabels={[t("Initializing…", "初始化工作区…")]}
                doneLabel={t("Ready", "已就绪")}
                onClick={() => void handleQuickInit()}
              />
              <button
                type="button"
                class="btn"
                onClick={() => setAppStore("repoModalOpen", true)}
              >
                <PhIcon name="folder-open" size={15} class="ph-anim-lift" />
                <span>{t("Open Folder", "打开目录")}</span>
              </button>
            </div>
          </div>
        }
      >
        {/* Full-bleed Native Split-Pane Workbench (always visible once workspace exists) */}
        <div class="fleet-workbench">
            {/* LEFT: Flat Task List & Compact Slot Strip */}
            <section class="fleet-console" aria-label="Tasks and worker slots">
              <div class="actors-tray">
                <Show when={totalCount() === 0 && dnaProposals().length === 0}>
                  <div class="queue-zero inline-empty" role="status">
                    <DotMatrix size="md" mode="idle" class="empty-mark" />
                    <div class="queue-zero-title">{t("No active tasks", "暂无进行中的任务")}</div>
                    <div class="queue-zero-sub">
                      {t("Deploy a solo agent or squad from the deck →", "在右侧总指挥台派发单兵或小队 →")}
                    </div>
                  </div>
                </Show>
                {/* Decision Group */}
                <Show when={decisionCount() > 0}>
                  <div class="actor-group" data-group="decision">
                    <div class="actor-group-label">
                      <span>{t("Decision", "待决策")}</span>
                      <span class="group-count-badge mono">{decisionCount()}</span>
                    </div>
                    <div class="actor-grid">
                      <Show when={pendingPlan()}>
                        {(ps) => {
                          const cid = () => `plan:${ps().plan.plan_id}`;
                          const selected = () => appStore.expandedCardId === cid();
                          return (
                            <button
                              type="button"
                              class="actor-pill task-capsule plan"
                              data-color="orchid"
                              data-card-id={cid()}
                              aria-pressed={selected()}
                              onClick={() => toggleExpandCard(cid())}
                            >
                              <span class="actor-icon" aria-hidden="true">
                                <PhIcon name="stack" size={15} />
                              </span>
                              <span class="actor-name">{ps().plan.original_prompt}</span>
                              <span class="actor-badge mono">{ps().plan.items.length}</span>
                            </button>
                          );
                        }}
                      </Show>

                      <For each={decisions()}>
                        {(task) => {
                          const cid = `task:${task.id}`;
                          const selected = () => appStore.expandedCardId === cid;
                          const color = () => (task.blocked_kind === "quota" ? "honey" : "peach");
                          return (
                            <button
                              type="button"
                              class={`actor-pill task-capsule decision ${task.blocked_kind === "quota" ? "quota" : ""}`}
                              data-color={color()}
                              data-card-id={cid}
                              aria-pressed={selected()}
                              onClick={() => toggleExpandCard(cid)}
                            >
                              <span class="actor-icon" aria-hidden="true">
                                <Show
                                  when={task.blocked_kind === "quota"}
                                  fallback={<PhIcon name="warning" size={15} class="ph-pulse-warn" />}
                                >
                                  <PhIcon name="gauge" size={15} class="ph-pulse-warn" />
                                </Show>
                              </span>
                              <span class="actor-name">{task.title}</span>
                              <span class="actor-agent" title={agentDisplayName(task.adapter_kind)}>
                                <AgentIcon kind={task.adapter_kind} size={12.5} />
                              </span>
                              <span class="actor-badge mono">{decisionShortBadge(task)}</span>
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                </Show>

                {/* Pending Harness DNA Proposals (hidden completely when 0) */}
                <Show when={dnaProposals().length > 0}>
                  <div class="dna-proposal-strip" data-group="dna">
                    <For each={dnaProposals().slice(0, 2)}>
                      {(prop) => (
                        <div class="dna-proposal-row">
                          <button
                            type="button"
                            class="dna-proposal-main"
                            onClick={() => openHarnessDnaModal(prop.project_id)}
                            title={prop.rationale}
                          >
                            <span class="dna-kind-pill mono" data-kind={prop.kind}>DNA</span>
                            <span class="dna-proposal-title">{prop.title}</span>
                            <span class="dna-hit mono">{prop.evidence_count}×</span>
                          </button>
                          <div class="dna-proposal-actions">
                            <LaunchButton
                              variant="adopt"
                              size="xs"
                              class="dna-adopt-btn"
                              state={dnaDoneId() === prop.id ? "done" : dnaBusyId() === prop.id ? "loading" : "idle"}
                              label={t("Adopt", "采纳")}
                              loadingLabels={[t("Saving…", "沉淀中…")]}
                              doneLabel={t("Learned", "已沉淀")}
                              onClick={() => void handleProposalAction(prop.id, true)}
                            />
                            <button
                              type="button"
                              class="btn ghost icon-btn sm dna-mini-btn"
                              disabled={dnaBusyId() === prop.id}
                              onClick={() => void handleProposalAction(prop.id, false)}
                              aria-label={t("Dismiss", "忽略")}
                            >
                              <X size={11.5} strokeWidth={2} />
                            </button>
                          </div>
                        </div>
                      )}
                    </For>
                  </div>
                </Show>

                {/* Ready Group */}
                <Show when={readies().length > 0}>
                  <div class="actor-group" data-group="ready">
                    <div class="actor-group-label">
                      <span>{t("Ready", "待验收")}</span>
                      <span class="group-count-badge mono">{readies().length}</span>
                    </div>
                    <div class="actor-grid">
                      <For each={readies()}>
                        {(task) => {
                          const cid = `task:${task.id}`;
                          const selected = () => appStore.expandedCardId === cid;
                          const acc = () => getLatestAcceptance(task.id);
                          return (
                            <button
                              type="button"
                              class="actor-pill task-capsule ready"
                              data-color="cobalt"
                              data-card-id={cid}
                              aria-pressed={selected()}
                              onClick={() => toggleExpandCard(cid)}
                            >
                              <span class="actor-icon" aria-hidden="true">
                                <PhIcon name="check-circle" size={15} class="ph-ready-icon" />
                              </span>
                              <span class="actor-name">{task.title}</span>
                              <span class="actor-agent" title={agentDisplayName(task.adapter_kind)}>
                                <AgentIcon kind={task.adapter_kind} size={12.5} />
                              </span>
                              <Show when={(acc()?.changed_files?.length ?? 0) > 0}>
                                <span class="actor-badge mono">{acc()!.changed_files.length}f</span>
                              </Show>
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                </Show>

                {/* Running Group */}
                <Show when={runnings().length > 0}>
                  <div class="actor-group" data-group="running">
                    <div class="actor-group-label">
                      <span>{t("Running", "运行中")}</span>
                      <span class="group-count-badge mono">{runnings().length}</span>
                    </div>
                    <div class="actor-grid">
                      <For each={runnings()}>
                        {(task, idx) => {
                          const cid = `task:${task.id}`;
                          const selected = () => appStore.expandedCardId === cid;
                          return (
                            <button
                              type="button"
                              class="actor-pill task-capsule running"
                              data-color="jade"
                              data-state="active"
                              data-card-id={cid}
                              aria-pressed={selected()}
                              onClick={() => toggleExpandCard(cid)}
                            >
                              <span class="actor-icon" aria-hidden="true">
                                <DotMatrix
                                  size="sm"
                                  mode={task.state === "reviewing" ? "reviewing" : "running"}
                                />
                              </span>
                              <span class="actor-name">{task.title}</span>
                              <span class="actor-agent" title={agentDisplayName(task.adapter_kind)}>
                                <AgentIcon kind={task.adapter_kind} size={12.5} />
                              </span>
                              <span class="actor-slot-tag mono">{slotCode(idx())}</span>
                              <span class="actor-badge mono">
                                {formatElapsed(task.updated_at || task.created_at, nowMs())}
                              </span>
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                </Show>
              </div>

              {/* Minimal Route Connector / Divider */}
              <div class="fleet-route-bar" aria-hidden="true">
                <Show
                  when={activeRunningSlot() && activeItem()?.kind === "running"}
                  fallback={<span class="fleet-route-idle-line" />}
                >
                  <span class="fleet-route-chip mono">
                    <span>
                      {actorShortLabel((activeItem() as Extract<CapsuleItem, { kind: "running" }>).task.title)}
                    </span>
                    <ArrowRight size={10.5} strokeWidth={2} />
                    <span>{activeRunningSlot()}</span>
                  </span>
                  <span class="fleet-route-dash" />
                </Show>
              </div>

              {/* Architectural Flat 4-Slot Strip */}
              <div class="console-section-head slots-head">
                <h2>{t("Worktree Slots", "Worktree 槽位")}</h2>
                <span class="busy-pill mono">
                  {runnings().length}/{slotCapacity()} {t("busy", "运行中")}
                </span>
              </div>

              <div class="slot-deck">
                <For each={slotList()}>
                  {(slot) => {
                    const occupied = () => Boolean(slot.task);
                    const selected = () =>
                      slot.task ? appStore.expandedCardId === `task:${slot.task.id}` : false;
                    return (
                      <button
                        type="button"
                        class={`slot-tile ${occupied() ? "occupied" : ""}`}
                        data-color={occupied() ? "jade" : undefined}
                        aria-pressed={selected()}
                        disabled={!occupied()}
                        onClick={() => slot.task && toggleExpandCard(`task:${slot.task.id}`)}
                      >
                        <div class="slot-tile-top">
                          <span class="slot-code-group">
                            <small class="mono">{slot.code}</small>
                            <Show when={slot.task}>
                              {(t) => (
                                <AgentIcon
                                  kind={t().adapter_kind}
                                  size={11.5}
                                  class="slot-agent-icon"
                                />
                              )}
                            </Show>
                          </span>
                          <DotMatrix
                            size="sm"
                            mode={
                              slot.task
                                ? slot.task.state === "reviewing"
                                  ? "reviewing"
                                  : "running"
                                : "idle"
                            }
                          />
                        </div>
                        <div class="slot-tile-foot">
                          <span class="slot-name">
                            {slot.task ? actorShortLabel(slot.task.title) : t("Standby", "空闲")}
                          </span>
                          <Show when={slot.task}>
                            {(t) => (
                              <span class="slot-meta mono">
                                {formatMB(t().disk_usage_bytes)}
                              </span>
                            )}
                          </Show>
                        </div>
                      </button>
                    );
                  }}
                </For>
              </div>
            </section>

            {/* RIGHT: Flat Native Result Inspector / Always-Ready Squad Command Deck */}
            <aside class="fleet-inspector" aria-label="Command deck and task inspector">
              <Show when={activeItem()} keyed fallback={<SquadCommandDeck />}>
                {(item) => {
                  const color = () => capsuleTone(item);
                  const milestones = () =>
                    item.kind === "plan"
                      ? [
                          {
                            label: t(
                              `Split into ${item.plan.items.length} isolated tasks`,
                              `拆分为 ${item.plan.items.length} 个独立任务`,
                            ),
                            time: t("NOW", "当前"),
                            tone: "decision" as const,
                          },
                          {
                            label: t("Awaiting confirmation to launch", "等待确认后启动"),
                            time: t("GATE", "待确认"),
                            tone: "decision" as const,
                          },
                        ]
                      : taskMilestones(item.task.id);

                  return (
                    <div class="inspector-active capsule-body" data-color={color()}>
                      {/* Clean Native Inspector Header */}
                      <div class="inspector-head">
                        <div class="inspector-title-block">
                          <div class="inspector-eyebrow mono">
                            <span class="inspector-status-dot" aria-hidden="true" />
                            <span>{capsuleKindMeta(item)}</span>
                            <Show when={activeIndexText()}>
                              <span>· {activeIndexText()}</span>
                            </Show>
                          </div>
                          <h2 class="inspector-title">{capsuleTitle(item)}</h2>
                        </div>
                        <div class="inspector-nav">
                          <button
                            type="button"
                            class="round-nav-btn"
                            title={t("Previous (↑)", "上一个 (↑)")}
                            aria-label={t("Previous task", "上一个任务")}
                            onClick={() => cycleExpandedCard(-1)}
                          >
                            <ChevronLeft size={14} strokeWidth={2} aria-hidden="true" />
                          </button>
                          <button
                            type="button"
                            class="round-nav-btn"
                            title={t("Next (↓)", "下一个 (↓)")}
                            aria-label={t("Next task", "下一个任务")}
                            onClick={() => cycleExpandedCard(1)}
                          >
                            <ChevronRight size={14} strokeWidth={2} aria-hidden="true" />
                          </button>
                          <button
                            type="button"
                            class="round-nav-btn"
                            title={t("Close (ESC)", "关闭 (ESC)")}
                            aria-label={t("Close inspector", "关闭详情")}
                            onClick={collapseExpandedCard}
                          >
                            <X size={13} strokeWidth={2} aria-hidden="true" />
                          </button>
                        </div>
                      </div>

                      {/* Minimal Milestone Timeline */}
                      <div class="inspector-timeline">
                        <For each={milestones()}>
                          {(m) => (
                            <div class={`milestone-row ${m.tone}`}>
                              <span class="milestone-dot" />
                              <span class="milestone-label">{m.label}</span>
                              <span class="milestone-time mono">{m.time}</span>
                            </div>
                          )}
                        </For>
                      </div>

                      {/* Direct Result Content (zero outer card box) */}
                      <div class="inspector-sheet">
                        <Switch>
                          <Match when={item.kind === "decision"}>
                            <DecisionFocusCard
                              task={(item as Extract<CapsuleItem, { kind: "decision" }>).task}
                              embedded
                            />
                          </Match>
                          <Match when={item.kind === "plan"}>
                            {(() => {
                              const p = item as Extract<CapsuleItem, { kind: "plan" }>;
                              return <PlanFocusCard projectId={p.projectId} plan={p.plan} embedded />;
                            })()}
                          </Match>
                          <Match when={item.kind === "acceptance"}>
                            <AcceptanceFocusCard
                              task={(item as Extract<CapsuleItem, { kind: "acceptance" }>).task}
                              embedded
                            />
                          </Match>
                          <Match when={item.kind === "running"}>
                            <RunningFocusCard
                              task={(item as Extract<CapsuleItem, { kind: "running" }>).task}
                              embedded
                            />
                          </Match>
                        </Switch>
                      </div>
                    </div>
                  );
                }}
              </Show>
            </aside>
          </div>
      </Show>
    </main>
  );
}

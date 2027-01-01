import { X } from "lucide-solid";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import {
  appStore,
  attentionCapsules,
  cycleExpandedCard,
  decisionTasks,
  ensureTaskDetail,
  expandedCapsule,
  openQuickDispatch,
  pendingPlan,
  quickInitWorkspace,
  readyTasks,
  runningTasks,
  setAppStore,
  syncAttentionFocus,
  toggleWho,
} from "../store/appStore";
import { t } from "../i18n";
import { harnessApi, openHarnessDnaModal } from "../api/harness";
import type { HarnessProposal } from "../types/protocol";
import { errorMessage } from "../utils/errors";
import { TaskInspector } from "./deck/TaskInspector";
import { PhIcon } from "./ui/PhIcon";
import { LaunchButton } from "./ui/LaunchButton";
import { WhoOverlay } from "./WhoOverlay";

function WorkspaceOnboarding() {
  const [quickInitializing, setQuickInitializing] = createSignal(false);
  const [quickInitError, setQuickInitError] = createSignal<string | null>(null);
  const handleQuickInit = async () => {
    setQuickInitializing(true);
    setQuickInitError(null);
    try {
      await quickInitWorkspace();
      openQuickDispatch();
    } catch (err) {
      setQuickInitError(errorMessage(err));
    } finally {
      setQuickInitializing(false);
    }
  };

  return (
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
        <button type="button" class="btn" onClick={() => setAppStore("repoModalOpen", true)}>
          <PhIcon name="folder-open" size={15} />
          <span>{t("Open Folder", "打开目录")}</span>
        </button>
      </div>
    </div>
  );
}

function createProposals(decisionCount: () => number, readyCount: () => number) {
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
    void appStore.dnaRevision;
    void decisionCount();
    void readyCount();
    void loadDnaProposals();
  });

  const handleProposalAction = async (id: string, adopt: boolean) => {
    setDnaBusyId(id);
    try {
      await harnessApi.resolveProposal(id, adopt);
      if (adopt) setDnaDoneId(id);
      await loadDnaProposals();
      setDnaDoneId(null);
    } catch {
      // Keep quiet on non-fatal errors; full error shown in DNA modal
    } finally {
      setDnaBusyId(null);
    }
  };

  return { dnaProposals, dnaBusyId, dnaDoneId, handleProposalAction };
}

function ProposalStrip({
  dnaProposals,
  dnaBusyId,
  dnaDoneId,
  handleProposalAction,
}: ReturnType<typeof createProposals>) {
  return (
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
                <span class="dna-kind-pill mono" data-kind={prop.kind}>
                  DNA
                </span>
                <span class="dna-proposal-title">{proposalTitle(prop.title)}</span>
                <span class="dna-hit mono">{prop.evidence_count}×</span>
              </button>
              <div class="dna-proposal-actions">
                <LaunchButton
                  variant="adopt"
                  size="xs"
                  class="dna-adopt-btn"
                  state={
                    dnaDoneId() === prop.id ? "done" : dnaBusyId() === prop.id ? "loading" : "idle"
                  }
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
  );
}

function proposalTitle(title: string): string {
  const match = title.match(/^Auto-allow `(.+)`$/);
  if (!match) return title;
  return t(`Auto-allow \`${match[1]}\``, `自动放行 \`${match[1]}\``);
}

function nextAttentionTitle(): string | null {
  const list = attentionCapsules();
  if (list.length < 2) return null;
  const idx = list.findIndex((item) => item.id === appStore.expandedCardId);
  const next = list[(idx + 1 + list.length) % list.length] ?? list[1];
  if (!next || next.id === appStore.expandedCardId) return null;
  return next.kind === "plan" ? next.plan.original_prompt : next.task.title;
}

export function FocusDeck() {
  const decisions = createMemo(decisionTasks);
  const readies = createMemo(readyTasks);
  const runnings = createMemo(runningTasks);
  const attention = createMemo(attentionCapsules);
  const decisionCount = () => decisions().length + (pendingPlan() ? 1 : 0);
  const proposals = createProposals(decisionCount, () => readies().length);
  const [nowMs, setNowMs] = createSignal(Date.now());

  createEffect(() => {
    void appStore.tasks;
    void appStore.activeProjectId;
    void appStore.activePlanSession?.plan.plan_id;
    void appStore.expandedCardId;
    void appStore.whoOpen;
    syncAttentionFocus();
  });

  createEffect(() => {
    const item = expandedCapsule();
    if (item && item.kind !== "plan" && !appStore.taskDetails[item.task.id]) {
      void ensureTaskDetail(item.task.id);
    }
    for (const card of attention()) {
      if (card.kind !== "plan" && !appStore.taskDetails[card.task.id]) {
        void ensureTaskDetail(card.task.id);
      }
    }
  });

  createEffect(() => {
    const needsClock = appStore.whoOpen || expandedCapsule()?.kind === "running";
    if (!needsClock) return;
    setNowMs(Date.now());
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    onCleanup(() => window.clearInterval(id));
  });

  const behindTitle = createMemo(nextAttentionTitle);
  const attentionIndex = createMemo(() =>
    attention().findIndex((card) => card.id === appStore.expandedCardId),
  );

  return (
    <main class="attention-stage">
      <Show
        when={!(appStore.mode === "live" && appStore.projects.length === 0)}
        fallback={<WorkspaceOnboarding />}
      >
        <div class="attention-shell">
          <section class="attention-main" aria-label={t("Current decision", "当前要处理的事")}>
            <Show
              when={expandedCapsule()}
              fallback={
                <div class="attention-zero queue-zero">
                  <div class="queue-zero-title">{t("All clear", "全部清零")}</div>
                  <div class="queue-zero-sub">
                    <Show
                      when={runnings().length > 0}
                      fallback={t("Press ⌘N to dispatch a task.", "按 ⌘N 派发任务。")}
                    >
                      {t(
                        `${runnings().length} running in the background. Press W to see who is doing what.`,
                        `${runnings().length} 件在后台运行。按 W 看谁在干什么。`,
                      )}
                    </Show>
                  </div>
                  <ProposalStrip {...proposals} />
                </div>
              }
            >
              <div class="attention-card-stack">
                <Show when={behindTitle()}>
                  <div class="attention-stack-edge" aria-hidden="true">
                    <span class="attention-stack-edge-label">{behindTitle()}</span>
                  </div>
                </Show>
                <Show when={expandedCapsule()}>
                  {(item) => <TaskInspector item={item()} now={nowMs()} />}
                </Show>
              </div>
            </Show>
          </section>

          <footer class="attention-dock">
            <div class="attention-dock-row">
              <div class="attention-dock-counts mono">
                <span data-count="decision">
                  {decisionCount()} {t("need you", "件等你")}
                </span>
                <span data-count="ready">
                  {readies().length} {t("to accept", "件待验收")}
                </span>
                <span data-count="running">
                  {runnings().length} {t("running", "件在跑")}
                </span>
              </div>
              <Show when={attentionIndex() >= 0 && attention().length > 1}>
                <span class="attention-dock-index mono">
                  {attentionIndex() + 1} / {attention().length}
                </span>
              </Show>
              <div class="attention-dock-actions">
                <button type="button" class="btn ghost sm" onClick={() => toggleWho()}>
                  {t("W Who", "W 谁在干什么")}
                </button>
                <button
                  type="button"
                  class="btn ghost sm"
                  disabled={attention().length < 2 && expandedCapsule()?.kind !== "running"}
                  onClick={() => cycleExpandedCard(1)}
                >
                  {t("Tab next", "Tab 下一件")}
                </button>
                <button
                  type="button"
                  class="btn sm"
                  disabled={appStore.mode === "live" && appStore.projects.length === 0}
                  onClick={() => openQuickDispatch()}
                >
                  {t("⌘N Dispatch", "⌘N 派发")}
                </button>
              </div>
            </div>
            <ProposalStrip {...proposals} />
          </footer>
        </div>
        <WhoOverlay now={nowMs()} />
      </Show>
    </main>
  );
}

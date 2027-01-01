import { X } from "lucide-solid";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import {
  appStore,
  decisionTasks,
  ensureTaskDetail,
  expandedCapsule,
  openQuickDispatch,
  pendingPlan,
  quickInitWorkspace,
  readyTasks,
  runningTasks,
  setAppStore,
} from "../store/appStore";
import { t } from "../i18n";
import { harnessApi, openHarnessDnaModal } from "../api/harness";
import type { HarnessProposal } from "../types/protocol";
import { errorMessage } from "../utils/errors";
import { TaskInspector } from "./deck/TaskInspector";
import { TaskTray } from "./deck/TaskTray";
import { WorktreeSlots } from "./deck/WorktreeSlots";
import { PhIcon } from "./ui/PhIcon";
import { LaunchButton } from "./ui/LaunchButton";
import { SquadCommandDeck } from "./SquadCommandDeck";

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
          <PhIcon name="folder-open" size={15} class="ph-anim-lift" />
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

export function FocusDeck() {
  const decisions = createMemo(decisionTasks);
  const readies = createMemo(readyTasks);
  const runnings = createMemo(runningTasks);
  const decisionCount = () => decisions().length + (pendingPlan() ? 1 : 0);
  const totalCount = () => decisionCount() + readies().length + runnings().length;
  const proposals = createProposals(decisionCount, () => readies().length);
  const [nowMs, setNowMs] = createSignal(Date.now());

  createEffect(() => {
    const ids = new Set([...decisions(), ...readies()].map((task) => task.id));
    const item = expandedCapsule();
    if (item && item.kind !== "plan") ids.add(item.task.id);
    for (const id of ids) {
      if (!appStore.taskDetails[id]) void ensureTaskDetail(id);
    }
  });

  createEffect(() => {
    if (runnings().length === 0) return;
    setNowMs(Date.now());
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    onCleanup(() => window.clearInterval(id));
  });

  const activeKey = createMemo(() => {
    const c = expandedCapsule();
    return c ? `${c.kind}:${c.id}` : null;
  });

  return (
    <main class={`fleet-stage ${totalCount() === 0 ? "empty" : ""}`}>
      <Show
        when={!(appStore.mode === "live" && appStore.projects.length === 0)}
        fallback={<WorkspaceOnboarding />}
      >
        <div class="fleet-workbench">
          <section class="fleet-console" aria-label="Tasks and worker slots">
            <TaskTray
              decisions={decisions()}
              decisionCount={decisionCount()}
              ready={readies()}
              running={runnings()}
              now={nowMs()}
              empty={totalCount() === 0 && proposals.dnaProposals().length === 0}
            >
              <ProposalStrip {...proposals} />
            </TaskTray>
            <WorktreeSlots tasks={runnings()} />
          </section>
          <aside class="fleet-inspector" aria-label="Command deck and task inspector">
            <Show when={activeKey()} keyed fallback={<SquadCommandDeck />}>
              <Show when={expandedCapsule()}>
                {(item) => <TaskInspector item={item()} now={nowMs()} />}
              </Show>
            </Show>
          </aside>
        </div>
      </Show>
    </main>
  );
}

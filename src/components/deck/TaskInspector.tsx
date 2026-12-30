import { ChevronLeft, ChevronRight, X } from "lucide-solid";
import { createMemo, For, Show } from "solid-js";
import {
  allCapsules,
  appStore,
  collapseExpandedCard,
  cycleExpandedCard,
  getLatestAcceptance,
  taskMilestones,
  type CapsuleItem,
} from "../../store/appStore";
import { t } from "../../i18n";
import { decisionKindTag, decisionTone } from "./presentation";
import { AcceptanceFocusCard } from "./AcceptanceFocusCard";
import { DecisionFocusCard } from "./DecisionFocusCard";
import { PlanFocusCard } from "./PlanFocusCard";
import { RunningFocusCard } from "./RunningFocusCard";

function capsuleTone(item: CapsuleItem): "peach" | "honey" | "orchid" | "cobalt" | "jade" {
  if (item.kind === "plan") return "orchid";
  if (item.kind === "acceptance") return "cobalt";
  if (item.kind === "running") return "jade";
  return decisionTone(item.task);
}

function capsuleKindMeta(item: CapsuleItem): string {
  if (item.kind === "plan") {
    return t(`PLAN · ${item.plan.items.length} TASKS`, `计划 · ${item.plan.items.length} 个任务`);
  }
  if (item.kind === "acceptance") {
    const acc = getLatestAcceptance(item.task.id);
    if (acc?.test_status === "passed") return t("READY · TESTS PASSED", "待验收 · 测试通过");
    if (acc?.test_status === "failed") return t("READY · TESTS FAILED", "待验收 · 测试失败");
    return t("READY TO ACCEPT", "待验收");
  }
  if (item.kind === "running") {
    return item.task.state === "reviewing" ? t("REVIEWING", "评审中") : t("RUNNING", "运行中");
  }
  return `${t("DECISION", "待决策")} · ${decisionKindTag(item.task)}`;
}

function capsuleTitle(item: CapsuleItem): string {
  return item.kind === "plan" ? item.plan.original_prompt : item.task.title;
}

function InspectorCard({ item }: { item: CapsuleItem }) {
  switch (item.kind) {
    case "decision":
      return <DecisionFocusCard task={item.task} embedded />;
    case "plan":
      return <PlanFocusCard projectId={item.projectId} plan={item.plan} embedded />;
    case "acceptance":
      return <AcceptanceFocusCard task={item.task} embedded />;
    case "running":
      return <RunningFocusCard task={item.task} embedded />;
  }
}

// The parent keys the inspector by capsule, remounting it when the selection changes.
export function TaskInspector({ item }: { item: CapsuleItem }) {
  const activeIndexText = createMemo(() => {
    const list = allCapsules();
    const cur = appStore.expandedCardId;
    const idx = list.findIndex((c) => c.id === cur);
    if (idx === -1) return "";
    return `${idx + 1} / ${list.length}`;
  });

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
    <div class="inspector-active capsule-body" data-color={capsuleTone(item)}>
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

      <div class="inspector-sheet">
        <InspectorCard item={item} />
      </div>
    </div>
  );
}

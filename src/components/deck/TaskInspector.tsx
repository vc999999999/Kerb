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

// Parent keys by capsule identity (`kind:id`); read `props.item` reactively so background
// HarnessEvents update state in-place without unmounting inputs or dropping focus.
export function TaskInspector(props: { item: CapsuleItem; now: number }) {
  const activeIndexText = createMemo(() => {
    const list = allCapsules();
    const cur = appStore.expandedCardId;
    const idx = list.findIndex((c) => c.id === cur);
    if (idx === -1) return "";
    return `${idx + 1} / ${list.length}`;
  });

  const milestones = createMemo(() => {
    const item = props.item;
    return item.kind === "plan"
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
  });

  return (
    <div class="inspector-active capsule-body" data-color={capsuleTone(props.item)}>
      <div class="inspector-head">
        <div class="inspector-title-block">
          <div class="inspector-eyebrow mono">
            <span class="inspector-status-dot" aria-hidden="true" />
            <span>{capsuleKindMeta(props.item)}</span>
            <Show when={activeIndexText()}>
              <span>· {activeIndexText()}</span>
            </Show>
          </div>
          <h2 class="inspector-title">{capsuleTitle(props.item)}</h2>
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
        <Show when={props.item.kind === "decision" && props.item}>
          {(it) => (
            <DecisionFocusCard task={(it() as Extract<CapsuleItem, { kind: "decision" }>).task} />
          )}
        </Show>
        <Show when={props.item.kind === "plan" && props.item}>
          {(it) => {
            const p = () => it() as Extract<CapsuleItem, { kind: "plan" }>;
            return <PlanFocusCard projectId={p().projectId} plan={p().plan} />;
          }}
        </Show>
        <Show when={props.item.kind === "acceptance" && props.item}>
          {(it) => <AcceptanceFocusCard task={(it() as Extract<CapsuleItem, { kind: "acceptance" }>).task} />}
        </Show>
        <Show when={props.item.kind === "running" && props.item}>
          {(it) => (
            <RunningFocusCard
              task={(it() as Extract<CapsuleItem, { kind: "running" }>).task}
              now={props.now}
            />
          )}
        </Show>
      </div>
    </div>
  );
}

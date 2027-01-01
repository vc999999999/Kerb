import { ChevronLeft, ChevronRight, X } from "lucide-solid";
import { createMemo, Match, Show, Switch } from "solid-js";
import {
  allCapsules,
  appStore,
  attentionCapsules,
  collapseExpandedCard,
  cycleExpandedCard,
  getLatestAcceptance,
  type CapsuleItem,
} from "../../store/appStore";
import { t } from "../../i18n";
import { decisionKindLabel, decisionTone } from "./presentation";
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
  return `${t("DECISION", "待决策")} · ${decisionKindLabel(item.task)}`;
}

function capsuleTitle(item: CapsuleItem): string {
  return item.kind === "plan" ? item.plan.original_prompt : item.task.title;
}

// Keep the inspector shell mounted. Swap card bodies by kind so same-kind
// switches update in place instead of remounting inputs.
export function TaskInspector(props: { item: CapsuleItem; now: number }) {
  const activeIndexText = createMemo(() => {
    const list =
      props.item.kind === "running"
        ? allCapsules().filter((item) => item.kind === "running")
        : attentionCapsules();
    const idx = list.findIndex((c) => c.id === appStore.expandedCardId);
    if (idx === -1) return "";
    return `${idx + 1} / ${list.length}`;
  });

  return (
    <div class="inspector-active" data-color={capsuleTone(props.item)} data-card-id={props.item.id}>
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
          <Show when={props.item.kind === "running"}>
            <button
              type="button"
              class="round-nav-btn"
              title={t("Close (ESC)", "关闭 (ESC)")}
              aria-label={t("Close inspector", "关闭详情")}
              onClick={collapseExpandedCard}
            >
              <X size={13} strokeWidth={2} aria-hidden="true" />
            </button>
          </Show>
        </div>
      </div>

      <div class="inspector-sheet">
        <Switch>
          <Match when={props.item.kind === "decision" ? props.item : undefined}>
            {(item) => (
              <DecisionFocusCard task={(item() as Extract<CapsuleItem, { kind: "decision" }>).task} />
            )}
          </Match>
          <Match when={props.item.kind === "plan" ? props.item : undefined}>
            {(item) => {
              const plan = () => item() as Extract<CapsuleItem, { kind: "plan" }>;
              return <PlanFocusCard projectId={plan().projectId} plan={plan().plan} />;
            }}
          </Match>
          <Match when={props.item.kind === "acceptance" ? props.item : undefined}>
            {(item) => (
              <AcceptanceFocusCard task={(item() as Extract<CapsuleItem, { kind: "acceptance" }>).task} />
            )}
          </Match>
          <Match when={props.item.kind === "running" ? props.item : undefined}>
            {(item) => (
              <RunningFocusCard
                task={(item() as Extract<CapsuleItem, { kind: "running" }>).task}
                now={props.now}
              />
            )}
          </Match>
        </Switch>
      </div>
    </div>
  );
}

import { For, Show, type JSX } from "solid-js";
import { appStore, getLatestAcceptance, pendingPlan, toggleExpandCard } from "../../store/appStore";
import { t } from "../../i18n";
import type { Task } from "../../types/protocol";
import { formatElapsed } from "../../utils/format";
import { AgentIcon, agentDisplayName } from "../ui/AgentIcon";
import { DotMatrix } from "../ui/DotMatrix";
import { PhIcon } from "../ui/PhIcon";
import { decisionKindTag, decisionTone, slotCode } from "./presentation";

function decisionShortBadge(task: Task): string {
  const tag = decisionKindTag(task);
  if (tag === "APPROVAL") return "PERM";
  if (tag === "CONFLICT") return "CONF";
  if (tag === "INTERRUPTED") return "STOP";
  if (tag === "QUESTION") return "ASK";
  if (tag === "ERROR") return "ERR";
  return tag;
}

type Group = "decision" | "ready" | "running";

function TaskGroup(props: { group: Group; title: string; count: number; children: JSX.Element }) {
  return (
    <Show when={props.count > 0}>
      <div class="actor-group" data-group={props.group}>
        <div class="actor-group-label">
          <span>{props.title}</span>
          <span class="group-count-badge mono">{props.count}</span>
        </div>
        <div class="actor-grid">{props.children}</div>
      </div>
    </Show>
  );
}

function TaskPill(props: {
  task: Task;
  group: Group;
  color: string;
  icon: JSX.Element;
  children: JSX.Element;
}) {
  const id = () => `task:${props.task.id}`;
  const variant = () =>
    props.group === "decision"
      ? `decision ${props.task.blocked_kind === "quota" ? "quota" : ""}`
      : props.group;
  return (
    <button
      type="button"
      class={`actor-pill task-capsule ${variant()}`}
      data-color={props.color}
      data-state={props.group === "running" ? "active" : undefined}
      data-card-id={id()}
      aria-pressed={appStore.expandedCardId === id()}
      onClick={() => toggleExpandCard(id())}
    >
      <span class="actor-icon" aria-hidden="true">
        {props.icon}
      </span>
      <span class="actor-name">{props.task.title}</span>
      <span class="actor-agent" title={agentDisplayName(props.task.adapter_kind)}>
        <AgentIcon kind={props.task.adapter_kind} size={12.5} />
      </span>
      {props.children}
    </button>
  );
}

function DecisionGroup(props: { tasks: Task[]; count: number }) {
  return (
    <TaskGroup group="decision" title={t("Decision", "待决策")} count={props.count}>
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

      <For each={props.tasks}>
        {(task) => (
          <TaskPill
            task={task}
            group="decision"
            color={decisionTone(task)}
            icon={
              <Show
                when={task.blocked_kind === "quota"}
                fallback={<PhIcon name="warning" size={15} class="ph-pulse-warn" />}
              >
                <PhIcon name="gauge" size={15} class="ph-pulse-warn" />
              </Show>
            }
          >
            <span class="actor-badge mono">{decisionShortBadge(task)}</span>
          </TaskPill>
        )}
      </For>
    </TaskGroup>
  );
}

function ReadyGroup(props: { tasks: Task[] }) {
  return (
    <TaskGroup group="ready" title={t("Ready", "待验收")} count={props.tasks.length}>
      <For each={props.tasks}>
        {(task) => {
          const fileCount = () => getLatestAcceptance(task.id)?.changed_files?.length ?? 0;
          return (
            <TaskPill
              task={task}
              group="ready"
              color="cobalt"
              icon={<PhIcon name="check-circle" size={15} class="ph-ready-icon" />}
            >
              <Show when={fileCount() > 0}>
                <span class="actor-badge mono">{fileCount()}f</span>
              </Show>
            </TaskPill>
          );
        }}
      </For>
    </TaskGroup>
  );
}

function RunningGroup(props: { tasks: Task[]; now: number }) {
  return (
    <TaskGroup group="running" title={t("Running", "运行中")} count={props.tasks.length}>
      <For each={props.tasks}>
        {(task, idx) => (
          <TaskPill
            task={task}
            group="running"
            color="jade"
            icon={
              <DotMatrix size="sm" mode={task.state === "reviewing" ? "reviewing" : "running"} />
            }
          >
            <span class="actor-slot-tag mono">{slotCode(idx())}</span>
            <span class="actor-badge mono">
              {formatElapsed(task.updated_at || task.created_at, props.now)}
            </span>
          </TaskPill>
        )}
      </For>
    </TaskGroup>
  );
}

export function TaskTray(props: {
  decisions: Task[];
  decisionCount: number;
  ready: Task[];
  running: Task[];
  now: number;
  empty: boolean;
  children: JSX.Element;
}) {
  return (
    <div class="actors-tray">
      <Show when={props.empty}>
        <div class="queue-zero inline-empty" role="status">
          <DotMatrix size="md" mode="idle" class="empty-mark" />
          <div class="queue-zero-title">{t("No active tasks", "暂无进行中的任务")}</div>
          <div class="queue-zero-sub">
            {t("Deploy a solo agent or squad from the deck →", "在右侧总指挥台派发单兵或小队 →")}
          </div>
        </div>
      </Show>

      <DecisionGroup tasks={props.decisions} count={props.decisionCount} />
      {props.children}
      <ReadyGroup tasks={props.ready} />
      <RunningGroup tasks={props.running} now={props.now} />
    </div>
  );
}

import { For, Show, type JSX } from "solid-js";
import {
  appStore,
  closeWho,
  decisionTasks,
  getLatestAcceptance,
  pendingPlan,
  readyTasks,
  runningTasks,
  toggleExpandCard,
} from "../store/appStore";
import { t } from "../i18n";
import type { Task } from "../types/protocol";
import { formatElapsed } from "../utils/format";
import { AgentIcon, agentDisplayName } from "./ui/AgentIcon";
import { DotMatrix } from "./ui/DotMatrix";
import { PhIcon } from "./ui/PhIcon";
import { decisionKindTag, decisionTone } from "./deck/presentation";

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

function WhoGroup(props: { group: Group; title: string; count: number; children: JSX.Element }) {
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

function WhoRow(props: {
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
      class={`actor-pill ${variant()}`}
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

export function WhoOverlay(props: { now: number }) {
  const decisions = () => decisionTasks();
  const readies = () => readyTasks();
  const runnings = () => runningTasks();
  const decisionCount = () => decisions().length + (pendingPlan() ? 1 : 0);
  const empty = () => decisionCount() + readies().length + runnings().length === 0;

  return (
    <Show when={appStore.whoOpen}>
      <div class="who-overlay" role="dialog" aria-label={t("Who is doing what", "谁在干什么")}>
        <button type="button" class="who-overlay-backdrop" aria-label={t("Close", "关闭")} onClick={closeWho} />
        <div class="who-overlay-panel">
          <div class="who-overlay-head">
            <div>
              <div class="who-overlay-kicker mono">WHO</div>
              <h2>{t("Who is doing what", "谁在干什么")}</h2>
            </div>
            <button type="button" class="btn ghost sm" onClick={closeWho}>
              {t("Close", "关闭")}
            </button>
          </div>
          <p class="who-overlay-lead">
            {t(
              "Running work stays quiet on the main screen. Open a row only when you want to look.",
              "运行中的工作不占主屏。只有你想看时再打开一行。",
            )}
          </p>

          <div class="actors-tray">
            <Show when={empty()}>
              <div class="queue-zero inline-empty" role="status">
                <div class="queue-zero-title">{t("No active tasks", "暂无进行中的任务")}</div>
                <div class="queue-zero-sub">{t("Press ⌘N to dispatch.", "按 ⌘N 派发。")}</div>
              </div>
            </Show>

            <WhoGroup group="decision" title={t("Decision", "待决策")} count={decisionCount()}>
              <Show when={pendingPlan()}>
                {(ps) => {
                  const cid = () => `plan:${ps().plan.plan_id}`;
                  return (
                    <button
                      type="button"
                      class="actor-pill plan"
                      data-color="orchid"
                      data-card-id={cid()}
                      aria-pressed={appStore.expandedCardId === cid()}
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
                {(task) => (
                  <WhoRow
                    task={task}
                    group="decision"
                    color={decisionTone(task)}
                    icon={
                      <Show
                        when={task.blocked_kind === "quota"}
                        fallback={<PhIcon name="warning" size={15} />}
                      >
                        <PhIcon name="gauge" size={15} />
                      </Show>
                    }
                  >
                    <span class="actor-badge mono">{decisionShortBadge(task)}</span>
                  </WhoRow>
                )}
              </For>
            </WhoGroup>

            <WhoGroup group="ready" title={t("Ready", "待验收")} count={readies().length}>
              <For each={readies()}>
                {(task) => {
                  const fileCount = () => getLatestAcceptance(task.id)?.changed_files?.length ?? 0;
                  return (
                    <WhoRow
                      task={task}
                      group="ready"
                      color="cobalt"
                      icon={<PhIcon name="check-circle" size={15} />}
                    >
                      <Show when={fileCount() > 0}>
                        <span class="actor-badge mono">{fileCount()}f</span>
                      </Show>
                    </WhoRow>
                  );
                }}
              </For>
            </WhoGroup>

            <WhoGroup group="running" title={t("Running", "运行中")} count={runnings().length}>
              <For each={runnings()}>
                {(task) => (
                  <WhoRow
                    task={task}
                    group="running"
                    color="jade"
                    icon={
                      <DotMatrix size="sm" mode={task.state === "reviewing" ? "reviewing" : "running"} />
                    }
                  >
                    <span class="actor-badge mono">
                      {formatElapsed(task.updated_at || task.created_at, props.now)}
                    </span>
                  </WhoRow>
                )}
              </For>
            </WhoGroup>
          </div>
        </div>
      </div>
    </Show>
  );
}

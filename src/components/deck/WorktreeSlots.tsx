import { ArrowRight } from "lucide-solid";
import { createMemo, For, Show } from "solid-js";
import { appStore, expandedCapsule, toggleExpandCard } from "../../store/appStore";
import { t } from "../../i18n";
import type { Task } from "../../types/protocol";
import { formatMB } from "../../utils/format";
import { AgentIcon } from "../ui/AgentIcon";
import { DotMatrix } from "../ui/DotMatrix";
import { slotCode } from "./presentation";

function actorShortLabel(title: string): string {
  const trimmed = title.trim();
  if (trimmed.length <= 12) return trimmed;
  return trimmed.slice(0, 11) + "…";
}

export function WorktreeSlots(props: { tasks: Task[] }) {
  const slots = createMemo(() =>
    Array.from({ length: Math.max(4, props.tasks.length) }, (_, index) => ({
      code: slotCode(index),
      task: props.tasks[index] ?? null,
    })),
  );
  const activeSlot = createMemo(() => {
    const item = expandedCapsule();
    if (item?.kind !== "running") return null;
    return slots().find((slot) => slot.task?.id === item.task.id);
  });

  return (
    <>
      <div class="fleet-route-bar" aria-hidden="true">
        <Show when={activeSlot()} fallback={<span class="fleet-route-idle-line" />}>
          {(slot) => (
            <>
              <span class="fleet-route-chip mono">
                <span>{actorShortLabel(slot().task.title)}</span>
                <ArrowRight size={10.5} strokeWidth={2} />
                <span>{slot().code}</span>
              </span>
              <span class="fleet-route-dash" />
            </>
          )}
        </Show>
      </div>
      <div class="console-section-head slots-head">
        <h2>{t("Worktree Slots", "Worktree 槽位")}</h2>
        <span class="busy-pill mono">
          {props.tasks.length}/{slots().length} {t("busy", "运行中")}
        </span>
      </div>

      <div class="slot-deck">
        <For each={slots()}>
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
                        <AgentIcon kind={t().adapter_kind} size={11.5} class="slot-agent-icon" />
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
                    {(t) => <span class="slot-meta mono">{formatMB(t().disk_usage_bytes)}</span>}
                  </Show>
                </div>
              </button>
            );
          }}
        </For>
      </div>
    </>
  );
}

import { createSignal, For, onCleanup, Show } from "solid-js";
import { produce } from "solid-js/store";
import { t } from "../../i18n";
import {
  appStore,
  cancelActivePlan,
  confirmActivePlan,
  projectName,
  setAppStore,
  showActionError,
  togglePlanEditing,
} from "../../store/appStore";
import type { PlanDraft } from "../../store/state";
import type { PlanPreviewPayload } from "../../types/protocol";
import { AgentIcon, agentDisplayName } from "../ui/AgentIcon";
import { LaunchButton, type LaunchState } from "../ui/LaunchButton";
import { PhIcon } from "../ui/PhIcon";

export function PlanFocusCard(props: { projectId: string; plan: PlanPreviewPayload }) {
  const [busy, setBusy] = createSignal(false);
  const [launchState, setLaunchState] = createSignal<LaunchState>("idle");
  let resetTimer: number | undefined;

  onCleanup(() => {
    if (resetTimer !== undefined) window.clearTimeout(resetTimer);
  });

  const session = () => appStore.planSessions.find((s) => s.plan.plan_id === props.plan.plan_id);
  const draft = () => session()?.draft;
  const lead = () => appStore.tasks.find((task) =>
    task.id === props.plan.plan_id && task.squad_role === "lead" && task.parent_task_id == null,
  );
  const items = () => draft()?.items ?? props.plan.items;
  const selectedIds = () => draft()?.selectedIds ?? props.plan.items.map((it) => it.id);
  const editing = () => Boolean(draft()?.editing);
  const chosenCount = () =>
    items().filter((it) => selectedIds().includes(it.id)).length;

  const editDraft = (change: (value: PlanDraft) => void) => {
    setAppStore("planSessions", (s) => s.plan.plan_id === props.plan.plan_id, "draft", produce(change));
  };

  const toggleItem = (id: string) => editDraft((value) => {
    const idx = value.selectedIds.indexOf(id);
    if (idx === -1) value.selectedIds.push(id);
    else value.selectedIds.splice(idx, 1);
  });

  const updateTitle = (id: string, title: string) => editDraft((value) => {
    const target = value.items.find((it) => it.id === id);
    if (target) target.title = title;
  });

  const removeItem = (id: string) => editDraft((value) => {
    value.items = value.items.filter((it) => it.id !== id);
    value.selectedIds = value.selectedIds.filter((x) => x !== id);
  });

  const handleConfirm = async () => {
    if (busy() || chosenCount() === 0) return;
    setBusy(true);
    setLaunchState("loading");
    try {
      await confirmActivePlan();
      setLaunchState("done");
      if (resetTimer !== undefined) window.clearTimeout(resetTimer);
      resetTimer = window.setTimeout(() => setLaunchState("idle"), 600);
    } catch (err) {
      setLaunchState("idle");
      showActionError(err);
    } finally {
      setBusy(false);
    }
  };

  return (
    <article class="focus-card plan embedded">
      <div class="focus-card-top">
        <span class="focus-tag plan">
          <span class="pill-dot plan" />
          <span>{t("PLAN", "计划")}</span>
          <Show when={lead()}>
            {(task) => <span>· {agentDisplayName(task().adapter_kind)} {t("Lead", "带队")}</span>}
          </Show>
        </span>
        <span class="focus-meta-right">
          <span>{projectName(props.projectId)}</span>
          <span>·</span>
          <span class="mono">{chosenCount()} / {items().length} {t("tasks", "个任务")}</span>
        </span>
      </div>

      <Show when={(props.plan.conflict_notes ?? []).length > 0}>
        <div class="focus-plan-warn">
          <For each={props.plan.conflict_notes ?? []}>
            {(note) => <div>{note}</div>}
          </For>
        </div>
      </Show>

      <div class="focus-plan-list">
        <For each={items()}>
          {(item, idx) => {
            const checked = () => selectedIds().includes(item.id);
            return (
              <div class={`plan-item ${checked() ? "" : "unchecked"}`}>
                <div class="plan-item-row">
                  <input
                    type="checkbox"
                    checked={checked()}
                    onChange={() => toggleItem(item.id)}
                  />
                  <span class="pill">#{idx() + 1}</span>
                  <Show when={item.template}>
                    <span class="pill">{item.template}</span>
                  </Show>
                  <Show
                    when={editing()}
                    fallback={<span class="focus-plan-item-title">{item.title}</span>}
                  >
                    <input
                      class="field-input"
                      style={{ flex: 1, padding: "4px 8px", "font-size": "13px" }}
                      type="text"
                      value={item.title}
                      onInput={(e) => updateTitle(item.id, e.currentTarget.value)}
                    />
                    <button
                      type="button"
                      class="btn ghost sm"
                      onClick={() => removeItem(item.id)}
                    >
                      {t("Remove", "移除")}
                    </button>
                  </Show>
                </div>
                <div class="focus-plan-item-meta">
                  <Show when={item.adapter_kind}>
                    {(ak) => (
                      <>
                        <span class="plan-agent-chip">
                          <AgentIcon kind={ak()} size={11.5} />
                          <span>{agentDisplayName(ak())}</span>
                        </span>
                        <span>·</span>
                      </>
                    )}
                  </Show>
                  <span>{item.scope_hint || "auto scope"}</span>
                  <span>·</span>
                  <span class="mono">{item.disk_limit_mb} MB / {item.timeout_secs}s</span>
                </div>
              </div>
            );
          }}
        </For>
      </div>

      <div class="focus-card-actions">
        <div class="focus-actions-main">
          <LaunchButton
            variant="launch"
            size="sm"
            state={launchState()}
            squadCount={chosenCount()}
            label={lead() ? t("Confirm plan", "确认计划") : t(`Launch (${chosenCount()})`, `启动 (${chosenCount()})`)}
            loadingLabels={[t("Confirming plan…", "正在确认计划…")]}
            doneLabel={t("Launched", "已启动")}
            kbd="Y"
            disabled={chosenCount() === 0}
            onClick={() => void handleConfirm()}
          />
          <button
            type="button"
            class={`btn sm ${editing() ? "active-toggle" : ""}`}
            onClick={togglePlanEditing}
          >
            <PhIcon name="pencil" size={13} class="ph-anim-tilt" />
            <span>{editing() ? t("Done Editing", "完成编辑") : t("Edit Plan", "编辑计划")}</span>
            <span class="kbd">E</span>
          </button>
        </div>

        <div class="focus-actions-util">
          <button
            type="button"
            class="btn ghost sm"
            disabled={busy()}
            onClick={() => void cancelActivePlan()}
          >
            <PhIcon name="x-circle" size={13.5} />
            <span>{t("Cancel", "取消")}</span>
            <span class="kbd">X</span>
          </button>
        </div>
      </div>
    </article>
  );
}

import { createSignal, For, Show } from "solid-js";
import { produce } from "solid-js/store";
import { t } from "../../i18n";
import {
  appStore,
  cancelActivePlan,
  confirmActivePlan,
  projectName,
  setAppStore,
  showActionError,
} from "../../store/appStore";
import type { PlanPreviewPayload } from "../../types/protocol";

export function PlanFocusCard(props: { projectId: string; plan: PlanPreviewPayload; embedded?: boolean }) {
  const [busy, setBusy] = createSignal(false);

  const draft = () => appStore.planDraft;
  const items = () => draft()?.items ?? props.plan.items;
  const selectedIds = () => draft()?.selectedIds ?? props.plan.items.map((it) => it.id);
  const editing = () => Boolean(draft()?.editing);
  const chosenCount = () =>
    items().filter((it) => selectedIds().includes(it.id)).length;

  const toggleItem = (id: string) => {
    setAppStore(
      produce((st) => {
        if (!st.planDraft) return;
        const idx = st.planDraft.selectedIds.indexOf(id);
        if (idx === -1) st.planDraft.selectedIds.push(id);
        else st.planDraft.selectedIds.splice(idx, 1);
      }),
    );
  };

  const updateTitle = (id: string, title: string) => {
    setAppStore(
      produce((st) => {
        if (!st.planDraft) return;
        const target = st.planDraft.items.find((it) => it.id === id);
        if (target) target.title = title;
      }),
    );
  };

  const removeItem = (id: string) => {
    setAppStore(
      produce((st) => {
        if (!st.planDraft) return;
        st.planDraft.items = st.planDraft.items.filter((it) => it.id !== id);
        st.planDraft.selectedIds = st.planDraft.selectedIds.filter((x) => x !== id);
      }),
    );
  };

  const toggleEditing = () => {
    setAppStore(
      produce((st) => {
        if (!st.planDraft) return;
        st.planDraft.editing = !st.planDraft.editing;
      }),
    );
  };

  const handleConfirm = async () => {
    if (busy() || chosenCount() === 0) return;
    setBusy(true);
    try {
      await confirmActivePlan();
    } catch (err) {
      showActionError(err);
    } finally {
      setBusy(false);
    }
  };

  return (
    <article class={`focus-card plan ${props.embedded ? "embedded" : ""}`}>
      <div class="focus-card-top">
        <span class="focus-tag plan">
          <span class="pill-dot plan" />
          <span>{t("PLAN", "计划")}</span>
        </span>
        <span class="focus-meta-right">
          <span>{projectName(props.projectId)}</span>
          <span>·</span>
          <span class="mono">{chosenCount()} / {items().length} {t("tasks", "个任务")}</span>
        </span>
      </div>

      <Show when={!props.embedded}>
        <h2 class="focus-card-title">{props.plan.original_prompt}</h2>
      </Show>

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
          <button
            type="button"
            class="btn primary sm"
            disabled={busy() || chosenCount() === 0}
            onClick={() => void handleConfirm()}
          >
            <span>{busy() ? t("Launching…", "启动中…") : t(`Launch (${chosenCount()})`, `启动 (${chosenCount()})`)}</span>
            <span class="kbd">Y</span>
          </button>
          <button
            type="button"
            class={`btn sm ${editing() ? "active-toggle" : ""}`}
            onClick={toggleEditing}
          >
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
            <span>{t("Cancel", "取消")}</span>
            <span class="kbd">X</span>
          </button>
        </div>
      </div>
    </article>
  );
}

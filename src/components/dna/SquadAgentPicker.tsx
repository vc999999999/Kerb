import { createMemo, For, Show } from "solid-js";
import { isAdapterEnabled } from "../../api/harness";
import { t } from "../../i18n";
import { appStore, effectiveProjectAdapter } from "../../store/appStore";
import type { AdapterKind } from "../../types/protocol";
import { AgentIcon, agentDisplayName } from "../ui/AgentIcon";

export function supportsSquad(kind: AdapterKind): boolean {
  return appStore.mode === "demo" || kind === "claude_code" || kind === "codex";
}

export function availableAdaptersForProject(
  projectId: string | null | undefined,
): AdapterKind[] {
  if (appStore.mode === "demo") {
    const demoAll: AdapterKind[] = ["codex", "opencode", "claude_code", "pi"];
    const filtered = demoAll.filter(isAdapterEnabled);
    return filtered.length > 0 ? filtered : demoAll;
  }
  const rt = projectId
    ? appStore.runtimeStatuses[projectId]
    : Object.values(appStore.runtimeStatuses)[0];
  const detected: AdapterKind[] = [];
  if (rt?.codex_available) detected.push("codex");
  if (rt?.opencode_available) detected.push("opencode");
  if (rt?.claude_available) detected.push("claude_code");
  if (rt?.cursor_available) detected.push("cursor");
  if (rt?.pi_available) detected.push("pi");
  if (detected.length > 0) {
    const filtered = detected.filter(isAdapterEnabled);
    return filtered.length > 0 ? filtered : detected;
  }

  return [projectId ? effectiveProjectAdapter(projectId) : appStore.globalSettings?.default_adapter ?? "opencode"];
}

export function SquadAgentPicker(props: {
  projectId: string | null | undefined;
  selected: AdapterKind[];
  onChange: (next: AdapterKind[]) => void;
  compact?: boolean;
}) {
  const options = createMemo(() => availableAdaptersForProject(props.projectId));

  const effectiveSelected = createMemo(() => {
    const avail = options();
    const kept = props.selected.filter((k) => avail.includes(k));
    return kept.length > 0 ? kept : [avail[0]];
  });

  const toggle = (kind: AdapterKind) => {
    const cur = effectiveSelected();
    if (cur.includes(kind)) {
      if (cur.length === 1) return; // Keep at least 1 agent selected
      props.onChange(cur.filter((k) => k !== kind));
    } else if (!supportsSquad(kind) || !cur.every(supportsSquad)) {
      props.onChange([kind]);
    } else {
      props.onChange([...cur, kind]);
    }
  };

  const changeLead = (value: string) => {
    const selected = effectiveSelected();
    const lead = selected.find((kind) => kind === value);
    if (lead) props.onChange([lead, ...selected.filter((kind) => kind !== lead)]);
  };

  return (
    <div class={`squad-pool-bar ${props.compact ? "compact" : ""}`}>
      <div class="squad-pool-pills" role="group" aria-label={t("Squad agents", "参战小队")}>
        <For each={options()}>
          {(kind) => {
            const active = () => effectiveSelected().includes(kind);
            return (
              <button
                type="button"
                class={`squad-agent-pill ${active() ? "active" : ""}`}
                aria-pressed={active()}
                onClick={() => toggle(kind)}
                title={supportsSquad(kind) ? agentDisplayName(kind) : t("Solo only: no pre-execution tool approval", "仅单兵：该 CLI 暂不支持执行前工具审批")}
              >
                <span class="squad-agent-led" aria-hidden="true" />
                <AgentIcon kind={kind} size={12.5} />
                <span>{agentDisplayName(kind)}</span>
                <Show when={!supportsSquad(kind)}><small>{t("Solo", "单兵")}</small></Show>
              </button>
            );
          }}
        </For>
      </div>
      <Show when={effectiveSelected().length > 1} fallback={
        <Show when={!props.compact}>
          <span class="squad-mode-hint mono">{t("Solo", "单兵")} · {agentDisplayName(effectiveSelected()[0])}</span>
        </Show>
      }>
        <div class="squad-roles">
          <label>
            {t("Lead & reviewer", "带队兼审查")}
            <select
              class="ai-composer-chip active"
              value={effectiveSelected()[0]}
              onChange={(e) => changeLead(e.currentTarget.value)}
            >
              <For each={effectiveSelected()}>
                {(kind) => <option value={kind}>{agentDisplayName(kind)}</option>}
              </For>
            </select>
          </label>
          <span>
            {t("Engineers", "工程师")} · {effectiveSelected().slice(1).map(agentDisplayName).join(", ")}
          </span>
        </div>
      </Show>
    </div>
  );
}

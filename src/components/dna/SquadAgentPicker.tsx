import { createMemo, For, Show } from "solid-js";
import { isAdapterEnabled } from "../../api/harness";
import { t } from "../../i18n";
import { appStore } from "../../store/appStore";
import type { AdapterKind, ExtendedRuntimeStatus } from "../../types/extensions";
import { AgentIcon, agentDisplayName } from "../ui/AgentIcon";

export function availableAdaptersForProject(
  projectId: string | null | undefined,
): AdapterKind[] {
  if (appStore.mode === "demo") {
    const demoAll: AdapterKind[] = ["codex", "opencode", "claude_code", "pi"];
    const filtered = demoAll.filter(isAdapterEnabled);
    return filtered.length > 0 ? filtered : demoAll;
  }
  const rt = (
    projectId
      ? appStore.runtimeStatuses[projectId]
      : Object.values(appStore.runtimeStatuses)[0]
  ) as ExtendedRuntimeStatus | null | undefined;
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

  const proj = projectId ? appStore.projects.find((p) => p.id === projectId) : undefined;
  const fallback = (proj?.adapter_override?.trim() ||
    appStore.globalSettings?.default_adapter ||
    "opencode") as AdapterKind;
  return [fallback];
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
    } else {
      props.onChange([...cur, kind]);
    }
  };

  const modeHint = () => {
    const cur = effectiveSelected();
    if (cur.length === 1) {
      return t(`Solo · ${agentDisplayName(cur[0])}`, `单兵 · ${agentDisplayName(cur[0])}`);
    }
    return t(
      `Squad (${cur.length}) · Lead splits & assigns`,
      `小队 (${cur.length}) · 总指挥自动拆派`,
    );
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
                title={agentDisplayName(kind)}
              >
                <span class="squad-agent-led" aria-hidden="true" />
                <AgentIcon kind={kind} size={12.5} />
                <span>{agentDisplayName(kind)}</span>
              </button>
            );
          }}
        </For>
      </div>
      <Show when={!props.compact}>
        <span class={`squad-mode-hint mono ${effectiveSelected().length >= 2 ? "squad" : ""}`}>
          {modeHint()}
        </span>
      </Show>
    </div>
  );
}

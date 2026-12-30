import { Trash2 } from "lucide-solid";
import { createSignal, For, Show } from "solid-js";
import { t } from "../../i18n";
import type { AdapterKind, AgentRouteStat, HarnessRule } from "../../types/extensions";
import { AgentIcon, agentDisplayName } from "../ui/AgentIcon";

const SCOPE_OPTIONS = ["rust", "frontend", "tests", "docs", "general"] as const;
const ADAPTER_OPTIONS: AdapterKind[] = ["codex", "opencode", "claude_code", "cursor", "pi"];

export function DnaRoutingSection(props: {
  routeStats: AgentRouteStat[];
  routePrefs: HarnessRule[];
  onPinRoute: (scope: string, adapter: AdapterKind) => void;
  onDeleteRule: (ruleId: string) => void;
}) {
  const [scope, setScope] = createSignal("rust");
  const [adapter, setAdapter] = createSignal<AdapterKind>("codex");

  return (
    <section class="dna-section">
      <div class="dna-section-head">
        <span>{t("Squad Routing & Scorecard", "小队分工与战绩")}</span>
        <span class="dna-section-hint">
          {t("Auto-routes tasks by scope", "按任务范围自动选择 Agent")}
        </span>
      </div>
      <Show when={props.routeStats.length > 0 || props.routePrefs.length > 0}>
        <table class="dna-score-table">
          <thead>
            <tr>
              <th>{t("Scope", "范围")}</th>
              <th>{t("Agent", "Agent")}</th>
              <th class="num">{t("First-Pass", "一次过率")}</th>
              <th class="num">{t("Merged", "合入")}</th>
              <th class="num">{t("Rework", "返工")}</th>
            </tr>
          </thead>
          <tbody>
            <For each={props.routeStats}>
              {(st) => {
                const rate = () =>
                  st.merged_count > 0
                    ? Math.round((st.first_pass_count * 100) / st.merged_count)
                    : 0;
                return (
                  <tr>
                    <td class="mono">{st.scope_tag}</td>
                    <td>
                      <span class="dna-agent-cell">
                        <AgentIcon kind={st.adapter_kind} size={13} />
                        <span>{agentDisplayName(st.adapter_kind)}</span>
                      </span>
                    </td>
                    <td class="num mono">{rate()}%</td>
                    <td class="num mono">{st.merged_count}</td>
                    <td class="num mono">{st.rework_count}</td>
                  </tr>
                );
              }}
            </For>
          </tbody>
        </table>
      </Show>
      <Show when={props.routePrefs.length > 0}>
        <div class="dna-list" style={{ "margin-top": "6px" }}>
          <For each={props.routePrefs}>
            {(rule) => (
              <div class="dna-rule-row">
                <div class="dna-rule-main">
                  <span class="dna-kind-pill mono" data-kind="route_pref">
                    {t("PIN", "路由")}
                  </span>
                  <span class="dna-code mono">{rule.pattern}</span>
                  <span class="dna-arrow">→</span>
                  <span class="dna-agent-cell">
                    <AgentIcon kind={rule.value} size={13} />
                    <span>{agentDisplayName(rule.value)}</span>
                  </span>
                  <span class="dna-hit mono">{rule.hit_count}×</span>
                </div>
                <button
                  type="button"
                  class="btn ghost icon-btn sm"
                  onClick={() => props.onDeleteRule(rule.id)}
                  aria-label={t("Remove route", "移除路由")}
                >
                  <Trash2 size={12} strokeWidth={1.9} />
                </button>
              </div>
            )}
          </For>
        </div>
      </Show>
      <div class="dna-add-row">
        <select
          class="field-input dna-select"
          value={scope()}
          onChange={(e) => setScope(e.currentTarget.value)}
        >
          <For each={SCOPE_OPTIONS}>{(sc) => <option value={sc}>{sc}</option>}</For>
        </select>
        <select
          class="field-input dna-select"
          value={adapter()}
          onChange={(e) => setAdapter(e.currentTarget.value as AdapterKind)}
        >
          <For each={ADAPTER_OPTIONS}>
            {(ad) => <option value={ad}>{agentDisplayName(ad)}</option>}
          </For>
        </select>
        <button
          type="button"
          class="btn sm"
          onClick={() => props.onPinRoute(scope(), adapter())}
        >
          {t("Pin Route", "锁定路由")}
        </button>
      </div>
    </section>
  );
}

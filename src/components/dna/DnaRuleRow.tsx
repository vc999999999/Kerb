import { Play, Trash2 } from "lucide-solid";
import { Show } from "solid-js";
import { t } from "../../i18n";
import type { HarnessRule, HarnessRuleKind } from "../../types/protocol";

export function dnaKindLabel(kind: HarnessRuleKind): string {
  switch (kind) {
    case "guard_allow":
      return t("ALLOW", "放行");
    case "guard_deny":
      return t("DENY", "拦截");
    case "verify_gate":
      return t("GATE", "门禁");
    case "pitfall":
      return t("PITFALL", "避坑");
    case "route_pref":
      return t("ROUTE", "路由");
    default:
      return kind;
  }
}

export function DnaRuleRow(props: {
  rule: HarnessRule;
  busy: boolean;
  onToggle: (rule: HarnessRule) => void;
  onDelete: (ruleId: string) => void;
  onProbe?: (command: string) => void;
}) {
  const isPitfall = () => props.rule.kind === "pitfall";
  const isGate = () => props.rule.kind === "verify_gate";

  return (
    <div class={`dna-rule-row ${props.rule.enabled ? "" : "disabled"}`}>
      <div class="dna-rule-main">
        <span class="dna-kind-pill mono" data-kind={props.rule.kind}>
          {dnaKindLabel(props.rule.kind)}
        </span>
        <span class={isPitfall() ? "dna-pitfall-text" : "dna-code mono"}>
          {props.rule.pattern}
        </span>
        <Show when={isGate()}>
          <span class="dna-rework mono">↻{props.rule.value || "2"}</span>
        </Show>
        <span class="dna-hit mono">{props.rule.hit_count}×</span>
        <Show when={!isGate()}>
          <span class="dna-source mono">{props.rule.source}</span>
        </Show>
      </div>
      <div class="dna-row-actions">
        <Show when={props.onProbe}>
          {(probe) => (
            <button
              type="button"
              class="btn ghost sm"
              disabled={props.busy}
              onClick={() => probe()(props.rule.pattern)}
            >
              <Play size={11} strokeWidth={2} />
              <span>{t("Probe", "试跑")}</span>
            </button>
          )}
        </Show>
        <button
          type="button"
          class={`btn ghost sm ${props.rule.enabled ? "dna-on" : ""}`}
          disabled={props.busy}
          onClick={() => props.onToggle(props.rule)}
        >
          {props.rule.enabled ? t("On", "启用") : t("Off", "停用")}
        </button>
        <button
          type="button"
          class="btn ghost icon-btn sm"
          disabled={props.busy}
          onClick={() => props.onDelete(props.rule.id)}
          aria-label={t("Delete rule", "删除规则")}
        >
          <Trash2 size={12} strokeWidth={1.9} />
        </button>
      </div>
    </div>
  );
}

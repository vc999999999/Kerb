import { Copy, Plus, X } from "lucide-solid";
import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { PhIcon } from "./ui/PhIcon";
import { dnaKindLabel, emitHarnessDnaChanged, harnessApi } from "../api/harness";
import { t } from "../i18n";
import { appStore } from "../store/appStore";
import type { HarnessDnaSnapshot, HarnessRule } from "../types/extensions";
import { DnaRoutingSection } from "./dna/DnaRoutingSection";
import { DnaRuleRow } from "./dna/DnaRuleRow";
import { LaunchButton } from "./ui/LaunchButton";

export function HarnessDnaModal(props: { projectId: string | null; onClose: () => void }) {
  const [snap, setSnap] = createSignal<HarnessDnaSnapshot | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [busyId, setBusyId] = createSignal<string | null>(null);
  const [adoptedId, setAdoptedId] = createSignal<string | null>(null);
  const [errorMsg, setErrorMsg] = createSignal<string | null>(null);
  const [noticeMsg, setNoticeMsg] = createSignal<string | null>(null);
  const [gateProbeNote, setGateProbeNote] = createSignal<string | null>(null);

  const [guardKind, setGuardKind] = createSignal<"guard_allow" | "guard_deny">("guard_allow");
  const [guardPattern, setGuardPattern] = createSignal("");
  const [gateCmd, setGateCmd] = createSignal("");
  const [gateRework, setGateRework] = createSignal("2");
  const [pitfallText, setPitfallText] = createSignal("");
  const [copiedCli, setCopiedCli] = createSignal(false);

  const project = createMemo(() =>
    props.projectId ? appStore.projects.find((p) => p.id === props.projectId) ?? null : null,
  );
  const rulesByKind = (kinds: string[]) =>
    (snap()?.rules ?? []).filter((r) => kinds.includes(r.kind));

  const loadSnapshot = async (pid: string) => {
    setLoading(true);
    setErrorMsg(null);
    try {
      setSnap(await harnessApi.getDna(pid));
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  };

  createEffect(() => {
    const pid = props.projectId;
    if (!pid) return;
    setNoticeMsg(null);
    setGateProbeNote(null);
    setCopiedCli(false);
    void loadSnapshot(pid);
  });

  const runAction = async (key: string | null, action: () => Promise<void>, refresh = true) => {
    if (key) setBusyId(key);
    setErrorMsg(null);
    try {
      await action();
      if (refresh && props.projectId) {
        await loadSnapshot(props.projectId);
        emitHarnessDnaChanged();
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      if (key) setBusyId(null);
    }
  };

  const handleAdopt = async (propId: string) => {
    setBusyId(propId);
    setErrorMsg(null);
    try {
      await harnessApi.resolveProposal(propId, true);
      setAdoptedId(propId);
      await new Promise((r) => window.setTimeout(r, 420));
      setAdoptedId(null);
      if (props.projectId) {
        await loadSnapshot(props.projectId);
        emitHarnessDnaChanged();
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const addGuard = () => {
    const pid = props.projectId;
    const pat = guardPattern().trim();
    if (!pid || !pat) return;
    void runAction(null, async () => {
      await harnessApi.createRule({ project_id: pid, kind: guardKind(), pattern: pat });
      setGuardPattern("");
    });
  };

  const addGate = () => {
    const pid = props.projectId;
    const cmd = gateCmd().trim();
    if (!pid || !cmd) return;
    void runAction(null, async () => {
      await harnessApi.createRule({ project_id: pid, kind: "verify_gate", pattern: cmd, value: gateRework() });
      setGateCmd("");
      setGateProbeNote(null);
    });
  };

  const addPitfall = () => {
    const pid = props.projectId;
    const text = pitfallText().trim();
    if (!pid || !text) return;
    void runAction(null, async () => {
      await harnessApi.createRule({ project_id: pid, kind: "pitfall", pattern: text });
      setPitfallText("");
    });
  };

  const probeGate = (cmd: string) => {
    const pid = props.projectId;
    if (!pid || !cmd.trim()) return;
    setGateProbeNote(null);
    void runAction(
      `probe:${cmd}`,
      async () => {
        const res = await harnessApi.probeVerifyGate(pid, cmd);
        setGateProbeNote(
          `${res.passed ? "PASS" : "FAIL"} (${res.exit_code})${res.output_tail ? ` · ${res.output_tail.slice(0, 140)}` : ""}`,
        );
      },
      false,
    );
  };

  const exportDna = () => {
    const pid = props.projectId;
    if (!pid) return;
    setNoticeMsg(null);
    void runAction(
      null,
      async () => {
        const res = await harnessApi.exportDna(pid);
        setNoticeMsg(
          res.startsWith("{")
            ? t("Demo snapshot generated (not written to disk).", "演示快照已生成（未写入磁盘）。")
            : `${t("Exported to ", "已导出至 ")}${res}`,
        );
      },
      false,
    );
  };

  const copyCli = async () => {
    try {
      await navigator.clipboard.writeText(`kerb-ctl spawn --title "Fix tests" --prompt "..." && kerb-ctl status`);
      setCopiedCli(true);
      window.setTimeout(() => setCopiedCli(false), 1800);
    } catch {
      // Clipboard optional
    }
  };

  const toggleRule = (rule: HarnessRule) =>
    void runAction(rule.id, async () => {
      await harnessApi.toggleRule(rule.id, !rule.enabled);
    });
  const deleteRule = (id: string) =>
    void runAction(id, async () => {
      await harnessApi.deleteRule(id);
    });

  return (
    <Show when={props.projectId}>
      <div class="modal-backdrop" onClick={(e) => e.target === e.currentTarget && props.onClose()}>
        <div class="modal dna-modal" role="dialog" aria-label="Harness DNA">
          <div class="modal-header">
            <div class="dna-modal-title-group">
              <h2 class="modal-title">{project()?.name ?? t("Workspace", "工作区")} · Harness DNA</h2>
              <span class="dna-subtle-tag mono">{t("3-power isolated", "三权分立")}</span>
            </div>
            <div style={{ display: "flex", "align-items": "center", gap: "6px" }}>
              <button type="button" class="btn ghost sm" onClick={exportDna} title={t("Export .kerb/harness.json", "导出 .kerb/harness.json")}>
                <PhIcon name="export" size={13} class="ph-anim-lift" />
                <span>{t("Export", "导出")}</span>
              </button>
              <button type="button" class="btn ghost sm" onClick={props.onClose}>
                {t("Close", "关闭")} <span class="kbd">ESC</span>
              </button>
            </div>
          </div>

          <Show when={errorMsg()}>
            <div class="inline-error-box" role="alert">{errorMsg()}</div>
          </Show>
          <Show when={noticeMsg()}>
            <div class="dna-notice mono">{noticeMsg()}</div>
          </Show>

          <div class="dna-scroll-body">
            <Show when={loading() && !snap()}>
              <div class="dna-empty">{t("Loading Harness DNA…", "正在加载 Harness DNA…")}</div>
            </Show>

            <Show when={(snap()?.proposals.length ?? 0) > 0}>
              <section class="dna-section">
                <div class="dna-section-head">
                  <span>{t("Pending Proposals", "待采纳提案")}</span>
                  <span class="group-count-badge mono">{snap()?.proposals.length}</span>
                </div>
                <div class="dna-list">
                  <For each={snap()?.proposals ?? []}>
                    {(prop) => (
                      <div class="dna-rule-row proposal">
                        <div class="dna-rule-main">
                          <span class="dna-kind-pill mono" data-kind={prop.kind}>{dnaKindLabel(prop.kind)}</span>
                          <div class="dna-rule-text">
                            <div class="dna-rule-title">
                              <span>{prop.title}</span>
                              <span class="dna-hit mono">{prop.evidence_count}×</span>
                              <Show when={prop.probe_status !== "none"}>
                                <span class={`dna-probe-tag mono ${prop.probe_status}`}>{prop.probe_status.toUpperCase()}</span>
                              </Show>
                            </div>
                            <div class="dna-rule-sub">{prop.rationale}</div>
                          </div>
                        </div>
                        <div class="dna-row-actions">
                          <Show when={prop.kind === "verify_gate"}>
                            <button type="button" class="btn ghost sm" disabled={busyId() === prop.id} onClick={() => void runAction(prop.id, async () => { await harnessApi.probeProposal(prop.id); })}>
                              <PhIcon name="play" size={12.5} class="ph-anim-nudge" />
                              <span>{t("Probe", "试跑")}</span>
                            </button>
                          </Show>
                          <LaunchButton
                            variant="adopt"
                            size="sm"
                            state={adoptedId() === prop.id ? "done" : busyId() === prop.id ? "loading" : "idle"}
                            label={t("Adopt", "采纳")}
                            loadingLabels={[t("Encoding…", "写入中…")]}
                            doneLabel={t("Learned", "已沉淀")}
                            onClick={() => void handleAdopt(prop.id)}
                          />
                          <button type="button" class="btn ghost sm" disabled={busyId() === prop.id} onClick={() => void runAction(prop.id, async () => { await harnessApi.resolveProposal(prop.id, false); })} aria-label={t("Dismiss", "忽略")}>
                            <X size={12} strokeWidth={2} />
                          </button>
                        </div>
                      </div>
                    )}
                  </For>
                </div>
              </section>
            </Show>

            <section class="dna-section">
              <div class="dna-section-head">
                <span>{t("Guardrail Habits", "权限习惯")}</span>
                <span class="dna-section-hint">{t("Safety floor is immutable", "高危安全底线不可放开")}</span>
              </div>
              <Show when={rulesByKind(["guard_allow", "guard_deny"]).length > 0} fallback={<div class="dna-empty">{t("No learned allow/deny rules yet.", "暂无已学习的放行/拦截规则。")}</div>}>
                <div class="dna-list">
                  <For each={rulesByKind(["guard_allow", "guard_deny"])}>
                    {(rule) => <DnaRuleRow rule={rule} busy={busyId() === rule.id} onToggle={toggleRule} onDelete={deleteRule} />}
                  </For>
                </div>
              </Show>
              <div class="dna-add-row">
                <select class="field-input dna-select" value={guardKind()} onChange={(e) => setGuardKind(e.currentTarget.value as "guard_allow" | "guard_deny")}>
                  <option value="guard_allow">{t("Allow", "放行")}</option>
                  <option value="guard_deny">{t("Deny", "拦截")}</option>
                </select>
                <input class="field-input mono" type="text" value={guardPattern()} onInput={(e) => setGuardPattern(e.currentTarget.value)} onKeyDown={(e) => e.key === "Enter" && !e.isComposing && addGuard()} placeholder={t("Command prefix, e.g. pnpm test", "命令前缀，如 pnpm test")} />
                <button type="button" class="btn sm" disabled={!guardPattern().trim()} onClick={addGuard}>
                  <Plus size={12} strokeWidth={2} />
                  <span>{t("Add", "添加")}</span>
                </button>
              </div>
            </section>

            <section class="dna-section">
              <div class="dna-section-head">
                <span>{t("Verify Gates & Pitfalls", "验收门禁与避坑规则")}</span>
                <span class="dna-section-hint">{t("Top 5 pitfalls injected per task", "每任务最多注入 5 条高频避坑")}</span>
              </div>
              <div class="dna-list">
                <For each={rulesByKind(["verify_gate"])}>
                  {(rule) => <DnaRuleRow rule={rule} busy={busyId() === rule.id || busyId() === `probe:${rule.pattern}`} onToggle={toggleRule} onDelete={deleteRule} onProbe={probeGate} />}
                </For>
                <For each={rulesByKind(["pitfall"])}>
                  {(rule) => <DnaRuleRow rule={rule} busy={busyId() === rule.id} onToggle={toggleRule} onDelete={deleteRule} />}
                </For>
              </div>
              <Show when={gateProbeNote()}>
                <div class="dna-notice mono">{gateProbeNote()}</div>
              </Show>
              <div class="dna-add-row">
                <input class="field-input mono" type="text" value={gateCmd()} onInput={(e) => setGateCmd(e.currentTarget.value)} onKeyDown={(e) => e.key === "Enter" && !e.isComposing && addGate()} placeholder={t("Verify gate command, e.g. cargo test --quiet", "验货命令，如 cargo test --quiet")} />
                <select class="field-input dna-select-sm mono" value={gateRework()} onChange={(e) => setGateRework(e.currentTarget.value)} title={t("Auto-rework rounds", "自动返工轮数")}>
                  <option value="0">↻0</option>
                  <option value="1">↻1</option>
                  <option value="2">↻2</option>
                  <option value="3">↻3</option>
                </select>
                <button type="button" class="btn sm" disabled={!gateCmd().trim()} onClick={addGate}>{t("Add Gate", "加门禁")}</button>
              </div>
              <div class="dna-add-row">
                <input class="field-input" type="text" value={pitfallText()} onInput={(e) => setPitfallText(e.currentTarget.value)} onKeyDown={(e) => e.key === "Enter" && !e.isComposing && addPitfall()} placeholder={t("Short pitfall rule, e.g. Use pnpm add instead of npm install", "简短避坑规则，如：本仓库使用 pnpm add")} />
                <button type="button" class="btn sm" disabled={!pitfallText().trim()} onClick={addPitfall}>{t("Add Pitfall", "加避坑")}</button>
              </div>
            </section>

            <DnaRoutingSection
              routeStats={snap()?.route_stats ?? []}
              routePrefs={rulesByKind(["route_pref"])}
              onPinRoute={(scope, adapter) =>
                props.projectId && void runAction(null, async () => {
                  await harnessApi.createRule({ project_id: props.projectId!, kind: "route_pref", pattern: scope, value: adapter });
                })
              }
              onDeleteRule={deleteRule}
            />

            <section class="dna-bridge-strip">
              <div class="dna-bridge-left">
                <span class={`proj-dot ${snap()?.control_sock_active ? "live" : ""}`} />
                <span class="mono dna-bridge-path">{snap()?.control_sock_path ?? "~/.kerb/control.sock"}</span>
                <span class="dna-source mono">
                  {snap()?.control_sock_active ? t("Active", "运行中") : appStore.mode === "demo" ? t("Demo", "演示") : t("Idle", "未连接")}
                </span>
              </div>
              <button type="button" class="btn ghost sm" onClick={() => void copyCli()}>
                <Copy size={11} strokeWidth={2} />
                <span>{copiedCli() ? t("Copied", "已复制") : "kerb-ctl"}</span>
              </button>
            </section>
          </div>
        </div>
      </div>
    </Show>
  );
}

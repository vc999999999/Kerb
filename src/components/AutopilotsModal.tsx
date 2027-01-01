import { errorMessage } from "../utils/errors";
import { Clock, Play, Plus, Trash2 } from "lucide-solid";
import { createEffect, createSignal, For, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import { t } from "../i18n";
import { appStore, projectName, showActionError } from "../store/appStore";
import type { Autopilot, AutopilotCreateInput } from "../types/protocol";
import { AgentIcon } from "./ui/AgentIcon";
import { ModalShell } from "./ui/ModalShell";

const INTERVAL_OPTIONS = [
  { value: 30, label: "30m" },
  { value: 60, label: "1h" },
  { value: 360, label: "6h" },
  { value: 1440, label: "Daily" },
];

function formatInterval(mins: number): string {
  if (mins >= 1440) return `${Math.round(mins / 1440)}d`;
  if (mins >= 60 && mins % 60 === 0) return `${mins / 60}h`;
  return `${mins}m`;
}

function formatNextRun(iso: string): string {
  const ts = Date.parse(iso);
  if (Number.isNaN(ts)) return "";
  const diffMins = Math.round((ts - Date.now()) / 60000);
  if (diffMins <= 0) return t("due soon", "即将执行");
  if (diffMins < 60) return t(`in ${diffMins}m`, `${diffMins} 分钟后`);
  const hrs = Math.round(diffMins / 60);
  return t(`in ${hrs}h`, `${hrs} 小时后`);
}

export function AutopilotsModal(props: { open: boolean; onClose: () => void }) {
  const [items, setItems] = createSignal<Autopilot[]>([]);
  const [loading, setLoading] = createSignal(false);
  const [creating, setCreating] = createSignal(false);
  const [name, setName] = createSignal("");
  const [prompt, setPrompt] = createSignal("");
  const [precheckCmd, setPrecheckCmd] = createSignal("");
  const [projectId, setProjectId] = createSignal("");
  const [intervalMins, setIntervalMins] = createSignal(60);
  const [errorMsg, setErrorMsg] = createSignal<string | null>(null);
  const [noticeMsg, setNoticeMsg] = createSignal<string | null>(null);
  // One in-flight action per row: without it a double click fires the request twice.
  const [rowBusyId, setRowBusyId] = createSignal<string | null>(null);
  // Deleting is irreversible, so it takes two clicks on the same row.
  const [confirmDeleteId, setConfirmDeleteId] = createSignal<string | null>(null);

  const onDeleteClick = (id: string) => {
    if (confirmDeleteId() !== id) {
      setConfirmDeleteId(id);
      return;
    }
    setConfirmDeleteId(null);
    const ap = items().find((item) => item.id === id);
    if (ap) void runRowAction(ap, () => handleDelete(ap));
  };

  const runRowAction = async (ap: Autopilot, action: () => Promise<void>) => {
    if (rowBusyId() !== null) return;
    setRowBusyId(ap.id);
    try {
      await action();
    } finally {
      setRowBusyId(null);
    }
  };

  const load = async () => {
    setLoading(true);
    setErrorMsg(null);
    try {
      setItems(await kerbApi.listAutopilots());
    } catch (err) {
      setErrorMsg(errorMessage(err));
    } finally {
      setLoading(false);
    }
  };

  createEffect(() => {
    if (props.open) {
      if (!projectId() && appStore.projects[0]) {
        setProjectId(appStore.projects[0].id);
      }
      setNoticeMsg(null);
      setConfirmDeleteId(null);
      void load();
    }
  });

  const handleCreate = async () => {
    const pid = projectId() || appStore.projects[0]?.id;
    if (!pid || !name().trim() || !prompt().trim()) return;
    setCreating(true);
    setErrorMsg(null);
    setNoticeMsg(null);
    try {
      const input: AutopilotCreateInput = {
        project_id: pid,
        name: name().trim(),
        prompt: prompt().trim(),
        precheck_command: precheckCmd().trim() || null,
        interval_minutes: intervalMins(),
      };
      await kerbApi.createAutopilot(input);
      setName("");
      setPrompt("");
      setPrecheckCmd("");
      await load();
    } catch (err) {
      setErrorMsg(errorMessage(err));
    } finally {
      setCreating(false);
    }
  };

  const handleToggle = async (ap: Autopilot) => {
    try {
      await kerbApi.toggleAutopilot(ap.id, !ap.enabled);
      await load();
    } catch (err) {
      showActionError(err);
    }
  };

  const handleDelete = async (ap: Autopilot) => {
    try {
      await kerbApi.deleteAutopilot(ap.id);
      await load();
    } catch (err) {
      showActionError(err);
    }
  };

  const handleRunNow = async (ap: Autopilot) => {
    setErrorMsg(null);
    setNoticeMsg(null);
    try {
      const res = await kerbApi.runAutopilotNow(ap.id);
      if (res.outcome === "precheck_passed") {
        setNoticeMsg(
          t(
            `"${ap.name}" pre-check passed · 0 tokens used.`,
            `「${ap.name}」前置检测通过 · 消耗 0 Token。`,
          ),
        );
        await load();
        return;
      }
      props.onClose();
    } catch (err) {
      setErrorMsg(errorMessage(err));
    }
  };

  return (
    <ModalShell
      open={props.open}
      onClose={props.onClose}
      class="autopilots-modal"
      width="min(520px, 94vw)"
      title={
        <span style={{ display: "inline-flex", "align-items": "center", gap: "8px" }}>
          <Clock size={15} strokeWidth={1.9} />
          <span>{t("Autopilots", "定时巡检")}</span>
        </span>
      }
    >

          <div class="autopilot-list">
            <Show
              when={!loading() && items().length > 0}
              fallback={
                <div class="autopilot-empty">
                  {loading()
                    ? t("Loading…", "加载中…")
                    : t(
                        "No scheduled checks yet. Autopilots run silently in the background and surface only results or blockers.",
                        "暂无定时巡检。Autopilots 在后台静默执行，仅在有结果或需要决策时出现。",
                      )}
                </div>
              }
            >
              <For each={items()}>
                {(ap) => (
                  <div class={`autopilot-row ${ap.enabled ? "" : "disabled"}`}>
                    <div class="autopilot-row-main">
                      <div class="autopilot-row-title">
                        <AgentIcon kind={ap.adapter_override ?? appStore.globalSettings?.default_adapter} size={12.5} />
                        <span>{ap.name}</span>
                        <span class="autopilot-interval mono">{formatInterval(ap.interval_minutes)}</span>
                        <Show when={ap.last_precheck_status === "passed_0_token"}>
                          <span class="autopilot-zero-badge mono">{t("0-token pass", "零 Token 通过")}</span>
                        </Show>
                      </div>
                      <div class="autopilot-row-meta mono">
                        <span>{projectName(ap.project_id)}</span>
                        <Show when={ap.precheck_command}>
                          <span class="autopilot-precheck">· {t("check:", "前置:")} {ap.precheck_command}</span>
                        </Show>
                        <Show when={ap.enabled}>
                          <span>· {formatNextRun(ap.next_run_at)}</span>
                        </Show>
                      </div>
                    </div>
                    <div class="autopilot-row-actions">
                      <button
                        type="button"
                        class="btn ghost sm"
                        title={t("Toggle enabled", "启用/暂停")}
                        disabled={rowBusyId() !== null}
                        onClick={() => void runRowAction(ap, () => handleToggle(ap))}
                      >
                        {ap.enabled ? t("On", "已启用") : t("Paused", "已暂停")}
                      </button>
                      <button
                        type="button"
                        class="btn ghost icon-btn"
                        title={t("Run now", "立即运行")}
                        aria-label={t("Run now", "立即运行")}
                        disabled={rowBusyId() !== null}
                        onClick={() => void runRowAction(ap, () => handleRunNow(ap))}
                      >
                        <Play size={13} strokeWidth={2} />
                      </button>
                      <button
                        type="button"
                        class={`btn ghost icon-btn ${confirmDeleteId() === ap.id ? "danger" : ""}`}
                        title={
                          confirmDeleteId() === ap.id
                            ? t("Click again to delete", "再次点击以删除")
                            : t("Delete", "删除")
                        }
                        aria-label={confirmDeleteId() === ap.id ? t("Confirm delete", "确认删除") : t("Delete autopilot", "删除巡检")}
                        disabled={rowBusyId() !== null}
                        onClick={() => onDeleteClick(ap.id)}
                      >
                        <Trash2 size={13} strokeWidth={1.9} />
                      </button>
                    </div>
                  </div>
                )}
              </For>
            </Show>
          </div>

          <Show when={appStore.projects.length > 0}>
            <div class="settings-divider" />
            <div class="autopilot-create">
              <div style={{ display: "grid", "grid-template-columns": "1fr 120px 88px", gap: "8px" }}>
                <input
                  class="field-input"
                  type="text"
                  value={name()}
                  onInput={(e) => setName(e.currentTarget.value)}
                  placeholder={t("Check name (e.g. Run unit tests)", "巡检名称（例如：跑单元测试）")}
                />
                <select
                  class="field-select"
                  value={projectId()}
                  onChange={(e) => setProjectId(e.currentTarget.value)}
                >
                  <For each={appStore.projects}>
                    {(p) => <option value={p.id}>{p.name}</option>}
                  </For>
                </select>
                <select
                  class="field-select mono"
                  value={String(intervalMins())}
                  onChange={(e) => setIntervalMins(Number(e.currentTarget.value))}
                >
                  <For each={INTERVAL_OPTIONS}>
                    {(opt) => (
                      <option value={String(opt.value)}>
                        {opt.value === 1440 ? t("Daily", "每天") : opt.label}
                      </option>
                    )}
                  </For>
                </select>
              </div>
              <input
                class="field-input mono"
                type="text"
                value={precheckCmd()}
                onInput={(e) => setPrecheckCmd(e.currentTarget.value)}
                placeholder={t(
                  "Pre-check command (optional · 0 tokens if exit 0, e.g. npm test)",
                  "前置检测命令（可选 · 成功消耗 0 Token，例如 npm test）",
                )}
              />
              <div style={{ display: "flex", gap: "8px" }}>
                <input
                  class="field-input"
                  style={{ flex: 1 }}
                  type="text"
                  value={prompt()}
                  onInput={(e) => setPrompt(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.isComposing) {
                      e.preventDefault();
                      void handleCreate();
                    }
                  }}
                  placeholder={t("Prompt to run (or fix pre-check failure)…", "执行指令（或前置检测失败后的修复指令）…")}
                />
                <button
                  type="button"
                  class="btn primary sm"
                  disabled={creating() || !name().trim() || !prompt().trim()}
                  onClick={() => void handleCreate()}
                >
                  <Plus size={13} strokeWidth={2.2} />
                  <span>{t("Add", "添加")}</span>
                </button>
              </div>
            </div>
          </Show>

          <Show when={noticeMsg()}>
            <div class="autopilot-notice" role="status">
              {noticeMsg()}
            </div>
          </Show>

          <Show when={errorMsg()}>
            <div class="inline-error-box" role="alert">
              {errorMsg()}
            </div>
          </Show>
    </ModalShell>
  );
}

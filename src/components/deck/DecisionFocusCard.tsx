import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import {
  appStore,
  getLatestConflictFiles,
  getUnresolvedDecision,
  projectName,
  replyCustomToDecision,
  resolveDecision,
  retryFailedTask,
  setAppStore,
  showActionError,
} from "../../store/appStore";
import { t } from "../../i18n";
import { formatMB, type DecisionAction, type Task } from "../../types/protocol";
import { AgentIcon, agentDisplayName } from "../ui/AgentIcon";
import { LaunchButton, type LaunchState } from "../ui/LaunchButton";
import { PhIcon } from "../ui/PhIcon";

function badgeLabel(kind: string | null | undefined, hasConflict: boolean): string {
  if (hasConflict) return t("CONFLICT", "冲突");
  switch (kind) {
    case "quota":
      return t("QUOTA", "配额");
    case "permission":
      return t("APPROVAL", "审批");
    case "question":
      return t("QUESTION", "确认");
    default:
      return t("ERROR", "报错");
  }
}

function displayDecisionActionLabel(act: DecisionAction): string {
  switch (act.id) {
    case "allow_once":
    case "allow":
    case "once":
      return t("Approve Once", "批准本次");
    case "allow_task":
    case "allow_always":
      return t("Allow for Task", "本任务同类放行");
    case "reject":
      return act.label.includes("换方案")
        ? t("Reject & Replan", "拒绝并换方案")
        : t("Reject", "拒绝");
    case "abort":
      return t("Abort", "中止");
    case "expand":
      return t("Expand +1GB", "扩容 +1GB");
    case "clean":
      return t("Clean Cache", "清理缓存");
    case "retry":
      return t("Retry", "重试");
    case "dismiss":
      return t("Dismiss", "暂缓");
    case "keep_manual":
      return t("Keep Branch", "保留分支");
    case "auto_rebase":
      return t("Auto Rebase", "自动变基");
    case "sample_rewrite":
      return t("Use Sample", "改用抽样");
    default:
      return act.label;
  }
}

function previewLines(raw: string): string {
  return raw
    .split("\n")
    .slice(0, 5)
    .join("\n");
}

export function DecisionFocusCard(props: { task: Task; embedded?: boolean }) {
  const [customReply, setCustomReply] = createSignal("");
  const [sending, setSending] = createSignal(false);
  const [busyActionId, setBusyActionId] = createSignal<string | null>(null);
  const [doneActionId, setDoneActionId] = createSignal<string | null>(null);
  let actionResetTimer: number | undefined;

  onCleanup(() => {
    if (actionResetTimer !== undefined) window.clearTimeout(actionResetTimer);
  });

  createEffect(() => {
    void props.task.id;
    setCustomReply("");
    setBusyActionId(null);
    setDoneActionId(null);
    if (actionResetTimer !== undefined) {
      window.clearTimeout(actionResetTimer);
      actionResetTimer = undefined;
    }
  });

  const actionState = (id: string): LaunchState => {
    if (doneActionId() === id) return "done";
    if (busyActionId() === id) return "loading";
    return "idle";
  };

  const handleResolve = async (
    dec: { card_id: string; kind: Parameters<typeof resolveDecision>[2] },
    act: DecisionAction,
  ) => {
    if (busyActionId() !== null) return;
    setBusyActionId(act.id);
    try {
      await resolveDecision(props.task.id, dec.card_id, dec.kind, act.id, act.label);
      setDoneActionId(act.id);
      if (actionResetTimer !== undefined) window.clearTimeout(actionResetTimer);
      actionResetTimer = window.setTimeout(() => setDoneActionId(null), 420);
    } finally {
      setBusyActionId(null);
    }
  };

  const handleRetry = async () => {
    if (busyActionId() !== null) return;
    setBusyActionId("__retry__");
    try {
      await retryFailedTask(props.task.id);
      setDoneActionId("__retry__");
      if (actionResetTimer !== undefined) window.clearTimeout(actionResetTimer);
      actionResetTimer = window.setTimeout(() => setDoneActionId(null), 420);
    } finally {
      setBusyActionId(null);
    }
  };

  const decision = () => getUnresolvedDecision(props.task.id);
  const conflictFiles = () => getLatestConflictFiles(props.task.id);
  const hasConflict = () =>
    props.task.stage.includes("冲突") || conflictFiles().length > 0;
  const kind = () => decision()?.kind ?? props.task.blocked_kind ?? "error";
  const isQuota = () => kind() === "quota";

  const checkpoints = () => appStore.taskDetails[props.task.id]?.checkpoints ?? [];

  const contextPreview = () => {
    const raw = decision()?.context_preview?.trim();
    if (raw) return previewLines(raw);
    if (conflictFiles().length > 0) {
      return conflictFiles().slice(0, 5).join("\n");
    }
    return "";
  };

  const isResume = () =>
    Boolean(props.task.session_id || props.task.stage.includes("重启中断"));

  const handleCustomSubmit = async () => {
    const body = customReply().trim();
    if (!body || sending()) return;
    setSending(true);
    try {
      await replyCustomToDecision(props.task.id, body);
      setCustomReply("");
    } catch (err) {
      showActionError(err);
    } finally {
      setSending(false);
    }
  };

  return (
    <article class={`focus-card decision ${isQuota() ? "quota" : ""} ${props.embedded ? "embedded" : ""}`}>
      <div class="focus-card-top">
        <span class={`focus-tag ${isQuota() ? "quota" : "decision"}`}>
          <span class={`pill-dot ${isQuota() ? "quota" : "decision"}`} />
          <span>{badgeLabel(kind(), hasConflict())}</span>
        </span>
        <span class="focus-meta-right">
          <span class="meta-agent">
            <AgentIcon kind={props.task.adapter_kind} size={12} />
            <span>{agentDisplayName(props.task.adapter_kind)}</span>
          </span>
          <span>·</span>
          <span>{projectName(props.task.project_id)}</span>
          <Show when={props.task.branch_name !== "local"}>
            <span>·</span>
            <span class="mono">{props.task.branch_name}</span>
          </Show>
          <span>·</span>
          <span class="mono">
            {formatMB(props.task.disk_usage_bytes)} / {formatMB(props.task.quota_disk_limit_bytes)}
          </span>
        </span>
      </div>

      <Show when={!props.embedded}>
        <h2 class="focus-card-title">{props.task.title}</h2>
      </Show>

      <p class="focus-card-summary">
        {decision()?.summary ??
          props.task.last_error_summary ??
          props.task.stage ??
          t("Waiting for your decision.", "等待你的决策。")}
      </p>

      <Show when={contextPreview()}>
        <pre class="focus-context-box">{contextPreview()}</pre>
      </Show>

      <div class="focus-card-actions">
        <div class="focus-actions-main">
          <Show
            when={decision()}
            fallback={
              <Show when={props.task.state === "failed"}>
                <LaunchButton
                  variant="approve"
                  size="sm"
                  state={actionState("__retry__")}
                  label={isResume() ? t("Resume", "恢复") : t("Retry", "重试")}
                  loadingLabels={[t("Applying…", "执行中…")]}
                  doneLabel={t("Done", "已执行")}
                  kbd="Y"
                  disabled={busyActionId() !== null && busyActionId() !== "__retry__"}
                  onClick={() => void handleRetry()}
                />
              </Show>
            }
          >
            {(dec) => (
              <For each={dec().actions}>
                {(act) => (
                  <Show
                    when={act.style === "primary" || act.style === "done"}
                    fallback={
                      <button
                        type="button"
                        class={`btn sm ${act.style ?? ""}`}
                        disabled={busyActionId() !== null}
                        onClick={() => void handleResolve(dec(), act)}
                      >
                        <Show when={act.id === "reject" || act.id === "abort"}>
                          <PhIcon name="x-circle" size={13.5} />
                        </Show>
                        <span>{displayDecisionActionLabel(act)}</span>
                        <Show when={act.key}>
                          <span class="kbd">{act.key}</span>
                        </Show>
                      </button>
                    }
                  >
                    <LaunchButton
                      variant="approve"
                      size="sm"
                      state={actionState(act.id)}
                      label={displayDecisionActionLabel(act)}
                      loadingLabels={[t("Applying…", "执行中…")]}
                      doneLabel={t("Done", "已执行")}
                      kbd={act.key}
                      disabled={busyActionId() !== null && busyActionId() !== act.id}
                      onClick={() => void handleResolve(dec(), act)}
                    />
                  </Show>
                )}
              </For>
            )}
          </Show>
        </div>

        <div class="focus-actions-util">
          <Show when={checkpoints().length > 0}>
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => setAppStore("checkpointModalTaskId", props.task.id)}
              title={t("Rollback to checkpoint (B)", "回滚到检查点 (B)")}
            >
              <PhIcon name="rollback" size={13.5} class="ph-anim-ccw" />
              <span>{t("Rollback", "回滚")}</span>
              <span class="kbd">B</span>
            </button>
          </Show>
          <button
            type="button"
            class="btn ghost sm"
            onClick={() => setAppStore("discardConfirmTaskId", props.task.id)}
            title={t("Discard task (X)", "丢弃任务 (X)")}
          >
            <PhIcon name="trash" size={13.5} class="ph-anim-wiggle" />
            <span>{t("Discard", "丢弃")}</span>
            <span class="kbd">X</span>
          </button>
        </div>
      </div>

      <div class="focus-reply-row">
        <input
          class="decision-custom-input"
          type="text"
          value={customReply()}
          onInput={(e) => setCustomReply(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.isComposing) {
              e.preventDefault();
              void handleCustomSubmit();
            }
          }}
          placeholder={t("Add an instruction to redirect…", "补充指令以调整方向…")}
        />
        <button
          type="button"
          class="btn ghost sm"
          disabled={sending() || !customReply().trim()}
          onClick={() => void handleCustomSubmit()}
        >
          <PhIcon name="send" size={13} class="ph-anim-send" />
          <span>{t("Send", "发送")}</span>
        </button>
      </div>
    </article>
  );
}

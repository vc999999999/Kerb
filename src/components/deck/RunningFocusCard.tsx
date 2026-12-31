import { createEffect, createMemo, createSignal, Show } from "solid-js";
import { kerbApi } from "../../api/kerb";
import { t } from "../../i18n";
import { DotMatrix } from "../ui/DotMatrix";
import { TaskActions } from "./TaskActions";
import { TaskMetaBar } from "./TaskMetaBar";
import {
  appStore,
  cancelActiveTask,
  clearQueuedFollowUp,
  openCheckpointDiff,
  queueTaskFollowUp,
  showActionError,
  steerTaskToSampling,
} from "../../store/appStore";
import type { Task } from "../../types/protocol";
import { formatElapsed, formatMB } from "../../utils/format";

export function RunningFocusCard(props: { task: Task; now: number }) {
  const [queueDraft, setQueueDraft] = createSignal("");
  const [steering, setSteering] = createSignal(false);
  const [steeringMsg, setSteeringMsg] = createSignal(false);
  const [steeredNotice, setSteeredNotice] = createSignal(false);

  const supportsLiveSteer = () =>
    appStore.mode === "live" && props.task.adapter_kind === "codex";

  createEffect(() => {
    void props.task.id;
    setQueueDraft("");
    setSteeredNotice(false);
  });

  const detail = () => appStore.taskDetails[props.task.id] ?? null;

  const latestCheckpoint = createMemo(() => {
    const cps = detail()?.checkpoints ?? [];
    if (cps.length === 0) return null;
    return { index: cps.length, cp: cps[cps.length - 1] };
  });

  const activeSamplingToken = createMemo(() => {
    const events = detail()?.events ?? [];
    for (let i = events.length - 1; i >= 0; --i) {
      const { kind, payload } = events[i];
      if (kind === "quota_warning" && payload.kind === "slow_query") {
        return typeof payload.sampling_token === "string"
          ? payload.sampling_token
          : null;
      }
      if (
        payload.sampling_finished ||
        kind === "acceptance_ready" ||
        kind === "error" ||
        kind === "decision_required" ||
        kind === "decision_resolved" ||
        (kind === "state_changed" &&
          payload.to === "running" &&
          !String(payload.stage).startsWith("慢查询预警"))
      ) {
        return null;
      }
    }
    return null;
  });

  const slowQuerySummary = createMemo(() => {
    const token = activeSamplingToken();
    if (!token) return null;
    const events = detail()?.events ?? [];
    for (let i = events.length - 1; i >= 0; --i) {
      const { kind, payload } = events[i];
      if (kind === "quota_warning" && payload.sampling_token === token) {
        return String(payload.summary ?? "Query is running slowly.");
      }
    }
    return null;
  });

  const queuedText = () => appStore.queuedFollowUps[props.task.id] ?? null;

  const diskRatio = () => {
    const limit = Math.max(1, props.task.quota_disk_limit_bytes);
    return Math.min(100, Math.round((props.task.disk_usage_bytes / limit) * 100));
  };

  const handleQueueSubmit = async () => {
    const val = queueDraft().trim();
    if (!val || steeringMsg()) return;
    if (appStore.mode === "live") {
      setSteeringMsg(true);
      try {
        const res = await kerbApi.steerTask(props.task.id, val);
        setQueueDraft("");
        if (res.delivered === "live_steer") {
          setSteeredNotice(true);
          window.setTimeout(() => setSteeredNotice(false), 2500);
        } else {
          queueTaskFollowUp(props.task.id, val);
        }
      } catch (err) {
        showActionError(err);
      } finally {
        setSteeringMsg(false);
      }
      return;
    }
    queueTaskFollowUp(props.task.id, val);
    setQueueDraft("");
  };

  const handleSteerSampling = async (token: string) => {
    if (steering()) return;
    setSteering(true);
    try {
      await steerTaskToSampling(props.task.id, token);
    } finally {
      setSteering(false);
    }
  };

  const handleOpenCpDiff = () => {
    const latest = latestCheckpoint();
    if (!latest) return;
    void openCheckpointDiff(
      props.task.id,
      latest.cp.id,
      `#${latest.index} · ${latest.cp.label}`,
    ).catch(showActionError);
  };

  return (
    <article class="focus-card running-card embedded">
      <TaskMetaBar
        task={props.task}
        leading={
          <span class="focus-tag running">
            <span class="pill-dot running live-breath" />
            <span>{props.task.state === "reviewing" ? t("REVIEWING", "评审中") : t("RUNNING", "运行中")}</span>
          </span>
        }
        trailing={
          <>
            <span>·</span>
            <span class="mono">{formatElapsed(props.task.updated_at || props.task.created_at, props.now)}</span>
            <span>·</span>
            <span class="mono">
              {formatMB(props.task.disk_usage_bytes)} / {formatMB(props.task.quota_disk_limit_bytes)} ({diskRatio()}%)
            </span>
          </>
        }
      />

      <div class="running-stage-summary">
        <span class="running-matrix-badge" aria-hidden="true">
          <DotMatrix
            size="sm"
            mode={props.task.state === "reviewing" ? "reviewing" : "running"}
          />
        </span>
        <span>{props.task.stage || t("Running silently in worktree", "正在 Worktree 中静默执行")}</span>
      </div>

      <Show when={slowQuerySummary() && activeSamplingToken()}>
        <div class="slow-query-banner">
          <div class="slow-query-main">
            <span class="pill-dot quota" />
            <span>{slowQuerySummary()}</span>
          </div>
          <Show when={appStore.mode === "live"}>
            <button
              type="button"
              class="btn sm"
              disabled={steering()}
              onClick={() => void handleSteerSampling(activeSamplingToken()!)}
            >
              {steering() ? t("Switching…", "切换中…") : t("Use Sample", "改用抽样")}
            </button>
          </Show>
        </div>
      </Show>

      <Show when={latestCheckpoint()}>
        {(latest) => (
          <div class="running-cp-row">
            <div class="running-cp-info">
              <span class="mono" style={{ color: "var(--text-muted)", "font-size": "11.5px" }}>
                {t("Snapshot", "快照")} #{latest().index}
              </span>
              <span class="running-cp-label">{latest().cp.label}</span>
              <span class="mono" style={{ color: "var(--text-muted)", "font-size": "11.5px" }}>
                {latest().cp.changed_files_count} {t("files", "个文件")}
              </span>
            </div>
            <Show when={appStore.mode === "live"}>
              <button type="button" class="btn ghost sm" onClick={handleOpenCpDiff}>
                {t("Snapshot Diff", "快照 Diff")}
              </button>
            </Show>
          </div>
        )}
      </Show>

      <Show when={steeredNotice()}>
        <div class="steered-live-notice">{t("Steered live", "已实时注入纠偏")}</div>
      </Show>

      <Show when={queuedText()}>
        {(q) => (
          <div class="queued-followup-bar">
            <span class="queued-followup-text">{t("Queued:", "已排队：")} {q()}</span>
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => clearQueuedFollowUp(props.task.id)}
            >
              {t("Cancel", "取消")}
            </button>
          </div>
        )}
      </Show>

      <div class="focus-card-actions">
        <div class="focus-actions-main">
          <button
            type="button"
            class="btn danger sm"
            onClick={() => void cancelActiveTask(props.task.id)}
          >
            {t("Stop Task", "停止任务")}
          </button>
        </div>
        <div class="focus-actions-util">
          <TaskActions
            taskId={props.task.id}
            discardTitle={t("Stop & discard task (X)", "停止并丢弃任务 (X)")}
          />
        </div>
      </div>

      <div class="focus-reply-row">
        <input
          class="decision-custom-input"
          type="text"
          value={queueDraft()}
          onInput={(e) => setQueueDraft(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.isComposing) {
              e.preventDefault();
              void handleQueueSubmit();
            }
          }}
          placeholder={
            supportsLiveSteer()
              ? t("Steer running agent live…", "实时向运行中的 Agent 注入纠偏…")
              : t("Queue a follow-up instruction…", "排队下一条补充指令…")
          }
        />
        <button
          type="button"
          class="btn ghost sm"
          disabled={steeringMsg() || !queueDraft().trim()}
          onClick={() => void handleQueueSubmit()}
        >
          {supportsLiveSteer() ? t("Steer", "纠偏") : t("Queue", "排队")}
        </button>
      </div>
    </article>
  );
}

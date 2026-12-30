import { createEffect, createMemo, createSignal, onCleanup, Show } from "solid-js";
import { DotMatrix } from "../ui/DotMatrix";
import {
  appStore,
  cancelActiveTask,
  clearQueuedFollowUp,
  openCheckpointDiff,
  projectName,
  queueTaskFollowUp,
  setAppStore,
  showActionError,
  steerTaskToSampling,
} from "../../store/appStore";
import { formatMB, type Task } from "../../types/protocol";

function formatElapsed(iso: string, nowMs: number): string {
  const start = Date.parse(iso);
  if (Number.isNaN(start)) return "0s";
  const secs = Math.max(0, Math.floor((nowMs - start) / 1000));
  if (secs < 60) return `${secs}s`;
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  return `${mins}m ${rem}s`;
}

export function RunningFocusCard(props: { task: Task; embedded?: boolean }) {
  const [nowMs, setNowMs] = createSignal(Date.now());
  const [queueDraft, setQueueDraft] = createSignal("");
  const [steering, setSteering] = createSignal(false);

  createEffect(() => {
    void props.task.id;
    setQueueDraft("");
  });

  createEffect(() => {
    setNowMs(Date.now());
    const id = window.setInterval(() => setNowMs(Date.now()), 1000);
    onCleanup(() => window.clearInterval(id));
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

  const handleQueueSubmit = () => {
    const val = queueDraft().trim();
    if (!val) return;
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
    <article class={`focus-card running-card ${props.embedded ? "embedded" : ""}`}>
      <div class="focus-card-top">
        <span class="focus-tag running">
          <span class="pill-dot running live-breath" />
          <span>{props.task.state === "reviewing" ? "REVIEWING" : "RUNNING"}</span>
        </span>
        <span class="focus-meta-right">
          <span>{projectName(props.task.project_id)}</span>
          <Show when={props.task.branch_name !== "local"}>
            <span>·</span>
            <span class="mono">{props.task.branch_name}</span>
          </Show>
          <span>·</span>
          <span class="mono">{formatElapsed(props.task.updated_at || props.task.created_at, nowMs())}</span>
          <span>·</span>
          <span class="mono">
            {formatMB(props.task.disk_usage_bytes)} / {formatMB(props.task.quota_disk_limit_bytes)} ({diskRatio()}%)
          </span>
        </span>
      </div>

      <Show when={!props.embedded}>
        <h2 class="focus-card-title">{props.task.title}</h2>
      </Show>

      <div class="running-stage-summary">
        <span class="running-matrix-badge" aria-hidden="true">
          <DotMatrix
            size="sm"
            mode={props.task.state === "reviewing" ? "reviewing" : "running"}
          />
        </span>
        <span>{props.task.stage || "Running silently in worktree"}</span>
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
              {steering() ? "Switching…" : "Use Sample"}
            </button>
          </Show>
        </div>
      </Show>

      <Show when={latestCheckpoint()}>
        {(latest) => (
          <div class="running-cp-row">
            <div class="running-cp-info">
              <span class="mono" style={{ color: "var(--text-muted)", "font-size": "11.5px" }}>
                Snapshot #{latest().index}
              </span>
              <span class="running-cp-label">{latest().cp.label}</span>
              <span class="mono" style={{ color: "var(--text-muted)", "font-size": "11.5px" }}>
                {latest().cp.changed_files_count} files
              </span>
            </div>
            <Show when={appStore.mode === "live"}>
              <button type="button" class="btn ghost sm" onClick={handleOpenCpDiff}>
                Snapshot Diff
              </button>
            </Show>
          </div>
        )}
      </Show>

      <Show when={queuedText()}>
        {(q) => (
          <div class="queued-followup-bar">
            <span class="queued-followup-text">Queued: {q()}</span>
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => clearQueuedFollowUp(props.task.id)}
            >
              Cancel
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
            Stop Task
          </button>
        </div>
        <div class="focus-actions-util">
          <Show when={(detail()?.checkpoints ?? []).length > 0}>
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => setAppStore("checkpointModalTaskId", props.task.id)}
            >
              <span>Checkpoints</span>
              <span class="kbd">B</span>
            </button>
          </Show>
          <button
            type="button"
            class="btn ghost sm"
            onClick={() => setAppStore("discardConfirmTaskId", props.task.id)}
          >
            <span>Discard</span>
            <span class="kbd">X</span>
          </button>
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
              handleQueueSubmit();
            }
          }}
          placeholder="Queue a follow-up instruction…"
        />
        <button
          type="button"
          class="btn ghost sm"
          disabled={!queueDraft().trim()}
          onClick={handleQueueSubmit}
        >
          Queue
        </button>
      </div>
    </article>
  );
}

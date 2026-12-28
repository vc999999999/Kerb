import { For, Show } from "solid-js";
import { resolveDecision } from "../../store/appStore";
import {
  formatHHMM,
  type DecisionRequiredPayload,
  type DecisionResolvedPayload,
} from "../../types/protocol";

export function DecisionCard(props: {
  taskId: string;
  timestamp: string;
  payload: DecisionRequiredPayload;
  resolved?: { timestamp: string; payload: DecisionResolvedPayload };
}) {
  const isQuota = () => props.payload.kind === "quota";

  return (
    <Show
      when={!props.resolved}
      fallback={
        <div class="card resolved">
          <span>
            ✓ [RESOLVED // {props.payload.kind.toUpperCase()}]{" "}
            {props.resolved!.payload.action_label}
          </span>
          <span>{formatHHMM(props.resolved!.timestamp)}</span>
        </div>
      }
    >
      <div class={`card decision ${isQuota() ? "quota" : ""}`}>
        <div class="card-banner">
          <span>BLOCKED // {props.payload.kind.toUpperCase()}</span>
          <span>{formatHHMM(props.timestamp)}</span>
        </div>
        <div class="card-body">
          <p class="card-summary">{props.payload.summary}</p>
          <Show when={props.payload.context_preview}>
            <pre class="code-box">{props.payload.context_preview}</pre>
          </Show>
          <div class="card-actions">
            <For each={props.payload.actions}>
              {(act) => (
                <button
                  class={`btn ${act.style ?? ""}`}
                  onClick={() =>
                    resolveDecision(
                      props.taskId,
                      props.payload.card_id,
                      props.payload.kind,
                      act.id,
                      act.label,
                    )
                  }
                >
                  {act.label}
                  <Show when={act.key}>
                    <span class="kbd">{act.key}</span>
                  </Show>
                </button>
              )}
            </For>
          </div>
        </div>
      </div>
    </Show>
  );
}

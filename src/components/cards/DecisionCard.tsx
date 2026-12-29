import { createSignal, For, Show } from "solid-js";
import { replyCustomToDecision, resolveDecision, showActionError } from "../../store/appStore";
import {
  formatHHMM,
  type DecisionRequiredPayload,
  type DecisionResolvedPayload,
} from "../../types/protocol";

function kindTitle(kind: string): string {
  switch (kind) {
    case "quota":
      return "配额超限";
    case "permission":
      return "请求授权";
    case "question":
      return "等待确认";
    default:
      return "执行报错";
  }
}

export function DecisionCard(props: {
  taskId: string;
  timestamp: string;
  payload: DecisionRequiredPayload;
  resolved?: { timestamp: string; payload: DecisionResolvedPayload };
}) {
  const [customText, setCustomText] = createSignal("");
  const [sending, setSending] = createSignal(false);
  const isQuota = () => props.payload.kind === "quota";

  const handleCustomReply = async () => {
    const body = customText().trim();
    if (!body || sending()) return;
    setSending(true);
    try {
      await replyCustomToDecision(props.taskId, body);
      setCustomText("");
    } catch (err) {
      showActionError(err);
    } finally {
      setSending(false);
    }
  };

  return (
    <Show
      when={!props.resolved}
      fallback={
        <div class="card resolved">
          <span>
            已处理（{kindTitle(props.payload.kind)}）：{props.resolved!.payload.action_label}
          </span>
          <span style={{ color: "var(--text-muted)" }}>
            {formatHHMM(props.resolved!.timestamp)}
          </span>
        </div>
      }
    >
      <div class={`card decision ${isQuota() ? "quota" : ""}`}>
        <div class="card-banner">
          <span class="card-banner-title">
            <span class={`status-dot ${isQuota() ? "quota" : "blocked"}`} />
            <span>{kindTitle(props.payload.kind)}</span>
          </span>
          <span class="card-banner-time">{formatHHMM(props.timestamp)}</span>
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
                  class={`btn sm ${act.style ?? ""}`}
                  onClick={() =>
                    void resolveDecision(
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

          <div class="decision-custom-row">
            <input
              class="decision-custom-input"
              type="text"
              value={customText()}
              onInput={(e) => setCustomText(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.isComposing) {
                  e.preventDefault();
                  void handleCustomReply();
                }
              }}
              placeholder="其他想法… 直接打字告诉 Agent 怎么处理"
            />
            <button
              class="btn ghost sm"
              disabled={sending() || !customText().trim()}
              onClick={() => void handleCustomReply()}
            >
              回复
            </button>
          </div>
        </div>
      </div>
    </Show>
  );
}

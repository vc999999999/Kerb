import { Match, mergeProps, Switch } from "solid-js";

export function normalizeAgentKey(raw?: string | null): string {
  const k = (raw ?? "").trim().toLowerCase();
  if (k === "claude" || k === "claude_code" || k === "claude-code") return "claude_code";
  if (k === "codex") return "codex";
  if (k === "cursor" || k === "cursor-agent" || k === "cursor_agent") return "cursor";
  if (k === "pi") return "pi";
  if (k === "gemini") return "gemini";
  if (k === "opencode") return "opencode";
  return "generic";
}

export function agentDisplayName(raw?: string | null): string {
  switch (normalizeAgentKey(raw)) {
    case "codex":
      return "Codex";
    case "claude_code":
      return "Claude";
    case "cursor":
      return "Cursor";
    case "pi":
      return "Pi";
    case "gemini":
      return "Gemini";
    case "opencode":
      return "OpenCode";
    default:
      return raw?.trim() || "Agent";
  }
}

/**
 * Clean, original, MIT-safe geometric SVG marks representing each local CLI runtime.
 * Designed monochrome-first to sit calmly in Kerb's 95% neutral / 5% Lagoon palette.
 */
export function AgentIcon(rawProps: {
  kind?: string | null;
  size?: number;
  class?: string;
}) {
  const props = mergeProps({ size: 13 }, rawProps);
  const key = () => normalizeAgentKey(props.kind);

  return (
    <svg
      class={`agent-icon agent-icon-${key()} ${props.class ?? ""}`}
      width={props.size}
      height={props.size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
    >
      <Switch
        fallback={
          <>
            <rect x="2.2" y="3" width="11.6" height="10" rx="2.4" stroke="currentColor" stroke-width="1.35" />
            <path d="M5.4 6.5L7.6 8L5.4 9.5M8.8 9.6H10.8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" />
          </>
        }
      >
        {/* Codex — interlocking geometric hex knot */}
        <Match when={key() === "codex"}>
          <path
            d="M8 2.2L12.6 4.9V10.1L8 12.8L3.4 10.1V4.9L8 2.2Z"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linejoin="round"
          />
          <circle cx="8" cy="7.5" r="2.1" stroke="currentColor" stroke-width="1.3" />
          <path d="M8 2.2V5.4M12.6 10.1L9.8 8.5M3.4 10.1L6.2 8.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" />
        </Match>

        {/* Claude Code — minimal 8-ray spark */}
        <Match when={key() === "claude_code"}>
          <path
            d="M8 2V14M2 8H14M3.8 3.8L12.2 12.2M12.2 3.8L3.8 12.2"
            stroke="currentColor"
            stroke-width="1.35"
            stroke-linecap="round"
          />
        </Match>

        {/* OpenCode — crisp open geometric frame */}
        <Match when={key() === "opencode"}>
          <path
            d="M3.2 4.6C3.2 3.7 3.9 3 4.8 3H11.2C12.1 3 12.8 3.7 12.8 4.6V11.4C12.8 12.3 12.1 13 11.2 13H4.8C3.9 13 3.2 12.3 3.2 11.4V4.6Z"
            stroke="currentColor"
            stroke-width="1.35"
          />
          <path
            d="M6.4 6.2H9.6V9.8H6.4V6.2Z"
            fill="currentColor"
          />
        </Match>

        {/* Cursor — clean isometric cube with pointer facet */}
        <Match when={key() === "cursor"}>
          <path
            d="M8 1.9L13.2 4.9V11.1L8 14.1L2.8 11.1V4.9L8 1.9Z"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linejoin="round"
          />
          <path
            d="M8 1.9L13.2 4.9L8 7.9L2.8 4.9L8 1.9Z"
            fill="currentColor"
            fill-opacity="0.22"
          />
          <path d="M8 7.9V14.1" stroke="currentColor" stroke-width="1.3" />
        </Match>

        {/* Pi — minimal geometric π */}
        <Match when={key() === "pi"}>
          <path
            d="M3 4.6H13M5.8 4.6V12.2M10.2 4.6V10.6C10.2 11.5 10.9 12.2 11.8 12.2"
            stroke="currentColor"
            stroke-width="1.45"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </Match>

        {/* Gemini — crisp 4-point star */}
        <Match when={key() === "gemini"}>
          <path
            d="M8 1.8C8.5 5.4 10.6 7.5 14.2 8C10.6 8.5 8.5 10.6 8 14.2C7.5 10.6 5.4 8.5 1.8 8C5.4 7.5 7.5 5.4 8 1.8Z"
            stroke="currentColor"
            stroke-width="1.3"
            stroke-linejoin="round"
          />
        </Match>
      </Switch>
    </svg>
  );
}

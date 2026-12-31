import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";

export type LaunchState = "idle" | "loading" | "done";
type LaunchVariant = "launch" | "merge" | "approve" | "adopt";
type LaunchSize = "md" | "sm" | "xs";

export function createLaunchAction(resetMs = 650) {
  const [state, setState] = createSignal<LaunchState>("idle");
  let timer: number | undefined;
  const clear = () => {
    if (timer !== undefined) {
      window.clearTimeout(timer);
      timer = undefined;
    }
  };
  onCleanup(clear);
  const flashDone = (after?: () => void) => {
    setState("done");
    clear();
    timer = window.setTimeout(() => {
      setState("idle");
      after?.();
    }, resetMs);
  };
  return { state, setState, flashDone, clearTimer: clear };
}

interface Cell {
  r: number;
  c: number;
  cx: number;
  cy: number;
}

const CELLS: Cell[] = [];
for (let r = 0; r < 3; r++) {
  for (let c = 0; c < 3; c++) {
    CELLS.push({ r, c, cx: 3 + c * 5, cy: 3 + r * 5 });
  }
}

const CHEVRON_DOTS = new Set(["0,0", "1,1", "2,0", "0,1", "1,2", "2,1"]);
const MERGE_DOTS = new Set(["0,0", "0,2", "1,1", "2,1"]);
const APPROVE_DOTS = new Set(["1,0", "2,1", "1,2", "0,2"]);
const SPARK_DOTS = new Set(["0,1", "1,0", "1,1", "1,2", "2,1"]);
const CHECK_DOTS = new Set(["1,0", "2,1", "1,2", "0,2"]);

function idleDotsFor(variant: LaunchVariant): Set<string> {
  switch (variant) {
    case "merge":
      return MERGE_DOTS;
    case "approve":
      return APPROVE_DOTS;
    case "adopt":
      return SPARK_DOTS;
    default:
      return CHEVRON_DOTS;
  }
}

function hoverDelayFor(variant: LaunchVariant, cell: Cell): string {
  switch (variant) {
    case "merge":
      return `${cell.r * 110}ms`;
    case "approve":
      return `${cell.c * 85}ms`;
    case "adopt":
      return `${(Math.abs(cell.r - 1) + Math.abs(cell.c - 1)) * 110}ms`;
    default:
      return `${cell.c * 90}ms`;
  }
}

export function LaunchButton(props: {
  state: LaunchState;
  label: string;
  loadingLabels: string[];
  doneLabel: string;
  squadCount?: number;
  variant?: LaunchVariant;
  size?: LaunchSize;
  kbd?: string;
  class?: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  const [stepIdx, setStepIdx] = createSignal(0);

  createEffect(() => {
    if (props.state !== "loading") {
      setStepIdx(0);
      return;
    }
    const labels = props.loadingLabels;
    if (labels.length <= 1) return;
    const id = window.setInterval(() => {
      setStepIdx((i) => (i + 1) % labels.length);
    }, 1050);
    onCleanup(() => window.clearInterval(id));
  });

  const variant = (): LaunchVariant => props.variant ?? "launch";
  const size = (): LaunchSize => props.size ?? "md";

  const displayText = () => {
    if (props.state === "loading") {
      return props.loadingLabels[stepIdx() % Math.max(1, props.loadingLabels.length)] ?? props.label;
    }
    if (props.state === "done") return props.doneLabel;
    return props.label;
  };

  const isSquad = () => variant() === "launch" && (props.squadCount ?? 1) >= 2;

  return (
    <button
      type="button"
      class={`launch-btn ${isSquad() ? "is-squad" : ""} ${props.class ?? ""}`.trim()}
      data-variant={variant()}
      data-size={size()}
      data-state={props.state}
      disabled={props.disabled || props.state === "loading"}
      onClick={() => props.onClick()}
    >
      <svg
        class="launch-matrix"
        viewBox="0 0 16 16"
        fill="none"
        aria-hidden="true"
      >
        <For each={CELLS}>
          {(cell) => {
            const key = `${cell.r},${cell.c}`;
            const active = () => {
              if (props.state === "done") return CHECK_DOTS.has(key);
              if (props.state === "loading") return true;
              return idleDotsFor(variant()).has(key);
            };
            const delay = () => {
              if (props.state === "loading") return `${(cell.r + cell.c) * 70}ms`;
              if (props.state === "done") return `${cell.c * 45}ms`;
              return hoverDelayFor(variant(), cell);
            };
            return (
              <circle
                class={`lm-dot ${active() ? "lm-lit" : "lm-dim"}`}
                data-col={cell.c}
                cx={cell.cx}
                cy={cell.cy}
                r={1.55}
                style={{ "animation-delay": delay() }}
              />
            );
          }}
        </For>
      </svg>

      <span class="launch-label-slot">
        <span class="launch-label" data-text={displayText()}>
          {displayText()}
        </span>
      </span>

      <Show when={props.kbd && props.state === "idle"}>
        <span class="kbd launch-kbd">{props.kbd}</span>
      </Show>
    </button>
  );
}

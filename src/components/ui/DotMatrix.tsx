import { For, mergeProps } from "solid-js";

export type DotMatrixMode =
  | "idle"
  | "running"
  | "reviewing"
  | "decision"
  | "quota"
  | "ready"
  | "plan";

interface DotCell {
  r: number;
  c: number;
  cx: number;
  cy: number;
  lit: boolean;
  delay: number;
  anim: "none" | "wave" | "scan" | "beacon";
}

const GRID_5X5_DECISION = new Set(["0,2", "1,2", "2,2", "4,2"]);
const GRID_5X5_QUOTA = new Set([
  "0,0", "0,1", "0,2", "0,3", "0,4",
  "1,1", "1,2", "1,3",
  "2,2",
  "3,1", "3,3",
  "4,0", "4,1", "4,2", "4,3", "4,4",
]);
const GRID_5X5_READY = new Set(["2,0", "3,1", "4,2", "3,3", "2,4", "1,4"]);
const GRID_5X5_PLAN = new Set([
  "0,0", "0,1", "1,0",
  "0,3", "0,4", "1,4",
  "3,0", "4,0", "4,1",
  "3,4", "4,3", "4,4",
  "2,2",
]);

function buildCells(size: "sm" | "md", mode: DotMatrixMode): DotCell[] {
  const n = size === "sm" ? 3 : 5;
  const view = size === "sm" ? 16 : 34;
  const pad = size === "sm" ? 3 : 5;
  const step = n > 1 ? (view - pad * 2) / (n - 1) : 0;
  const cells: DotCell[] = [];

  for (let r = 0; r < n; r++) {
    for (let c = 0; c < n; c++) {
      const key = `${r},${c}`;
      let lit = false;
      let delay = 0;
      let anim: DotCell["anim"] = "none";

      if (mode === "running") {
        lit = true;
        anim = "wave";
        delay = (r + c) * (size === "sm" ? 110 : 85);
      } else if (mode === "reviewing") {
        lit = true;
        anim = "scan";
        delay = c * (size === "sm" ? 150 : 120);
      } else if (mode === "decision") {
        lit = size === "sm" ? c === 1 : GRID_5X5_DECISION.has(key);
        anim = lit ? "beacon" : "none";
        delay = r * 70;
      } else if (mode === "quota") {
        lit = size === "sm" ? (r !== 1 || c === 1) : GRID_5X5_QUOTA.has(key);
        anim = lit ? "beacon" : "none";
        delay = (r + c) * 60;
      } else if (mode === "ready") {
        lit =
          size === "sm"
            ? key === "1,0" || key === "2,1" || key === "0,2" || key === "1,2"
            : GRID_5X5_READY.has(key);
      } else if (mode === "plan") {
        lit =
          size === "sm"
            ? key === "0,0" || key === "0,2" || key === "2,0" || key === "2,2" || key === "1,1"
            : GRID_5X5_PLAN.has(key);
      }

      cells.push({
        r,
        c,
        cx: pad + c * step,
        cy: pad + r * step,
        lit,
        delay,
        anim,
      });
    }
  }
  return cells;
}

export function DotMatrix(rawProps: {
  mode: DotMatrixMode;
  size?: "sm" | "md";
  class?: string;
}) {
  const props = mergeProps({ size: "md" as const }, rawProps);
  const viewBox = () => (props.size === "sm" ? "0 0 16 16" : "0 0 34 34");
  const radius = () => (props.size === "sm" ? 1.65 : 2.15);
  const cells = () => buildCells(props.size, props.mode);

  return (
    <svg
      class={`dot-matrix dot-matrix-${props.size} dm-mode-${props.mode} ${props.class ?? ""}`}
      viewBox={viewBox()}
      fill="none"
      aria-hidden="true"
    >
      <For each={cells()}>
        {(cell) => (
          <circle
            class={`dm-dot ${cell.lit ? "dm-lit" : "dm-dim"} ${cell.anim !== "none" ? `dm-${cell.anim}` : ""}`}
            cx={cell.cx}
            cy={cell.cy}
            r={radius()}
            style={
              cell.anim !== "none"
                ? { "animation-delay": `${cell.delay}ms` }
                : undefined
            }
          />
        )}
      </For>
    </svg>
  );
}

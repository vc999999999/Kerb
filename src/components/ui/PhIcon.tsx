import arrowCcwSvg from "@phosphor-icons/core/assets/duotone/arrow-counter-clockwise-duotone.svg?raw";
import checkCircleSvg from "@phosphor-icons/core/assets/duotone/check-circle-duotone.svg?raw";
import clockSvg from "@phosphor-icons/core/assets/duotone/clock-countdown-duotone.svg?raw";
import dnaSvg from "@phosphor-icons/core/assets/duotone/dna-duotone.svg?raw";
import exportSvg from "@phosphor-icons/core/assets/duotone/export-duotone.svg?raw";
import folderOpenSvg from "@phosphor-icons/core/assets/duotone/folder-open-duotone.svg?raw";
import gaugeSvg from "@phosphor-icons/core/assets/duotone/gauge-duotone.svg?raw";
import gearSvg from "@phosphor-icons/core/assets/duotone/gear-six-duotone.svg?raw";
import gitBranchSvg from "@phosphor-icons/core/assets/duotone/git-branch-duotone.svg?raw";
import gitDiffSvg from "@phosphor-icons/core/assets/duotone/git-diff-duotone.svg?raw";
import lightningSvg from "@phosphor-icons/core/assets/duotone/lightning-duotone.svg?raw";
import paperPlaneSvg from "@phosphor-icons/core/assets/duotone/paper-plane-tilt-duotone.svg?raw";
import pencilSvg from "@phosphor-icons/core/assets/duotone/pencil-simple-duotone.svg?raw";
import playSvg from "@phosphor-icons/core/assets/duotone/play-duotone.svg?raw";
import plusSvg from "@phosphor-icons/core/assets/duotone/plus-duotone.svg?raw";
import shieldCheckSvg from "@phosphor-icons/core/assets/duotone/shield-check-duotone.svg?raw";
import shieldWarningSvg from "@phosphor-icons/core/assets/duotone/shield-warning-duotone.svg?raw";
import sparkleSvg from "@phosphor-icons/core/assets/duotone/sparkle-duotone.svg?raw";
import stackSvg from "@phosphor-icons/core/assets/duotone/stack-duotone.svg?raw";
import terminalSvg from "@phosphor-icons/core/assets/duotone/terminal-window-duotone.svg?raw";
import trashSvg from "@phosphor-icons/core/assets/duotone/trash-duotone.svg?raw";
import warningSvg from "@phosphor-icons/core/assets/duotone/warning-duotone.svg?raw";
import xCircleSvg from "@phosphor-icons/core/assets/duotone/x-circle-duotone.svg?raw";

const ICONS = {
  dna: dnaSvg,
  sparkle: sparkleSvg,
  terminal: terminalSvg,
  "git-branch": gitBranchSvg,
  "git-diff": gitDiffSvg,
  rollback: arrowCcwSvg,
  trash: trashSvg,
  pencil: pencilSvg,
  "x-circle": xCircleSvg,
  send: paperPlaneSvg,
  "shield-check": shieldCheckSvg,
  "shield-warning": shieldWarningSvg,
  lightning: lightningSvg,
  clock: clockSvg,
  gear: gearSvg,
  plus: plusSvg,
  "folder-open": folderOpenSvg,
  "check-circle": checkCircleSvg,
  warning: warningSvg,
  gauge: gaugeSvg,
  stack: stackSvg,
  play: playSvg,
  export: exportSvg,
} as const;

export type PhIconName = keyof typeof ICONS;

export function PhIcon(props: {
  name: PhIconName;
  size?: number;
  class?: string;
}) {
  return (
    <span
      class={`ph-icon ${props.class ?? ""}`.trim()}
      style={{
        width: `${props.size ?? 14}px`,
        height: `${props.size ?? 14}px`,
      }}
      innerHTML={ICONS[props.name]}
      aria-hidden="true"
    />
  );
}

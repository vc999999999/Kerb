import { Show, type JSX } from "solid-js";
import { projectName } from "../../store/appStore";
import type { Task } from "../../types/protocol";
import { formatMB } from "../../utils/format";
import { AgentIcon, agentDisplayName } from "../ui/AgentIcon";

export function TaskMetaBar(props: { task: Task; leading: JSX.Element; trailing?: JSX.Element }) {
  return (
    <div class="focus-card-top">
      {props.leading}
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
        <Show
          when={props.trailing}
          fallback={
            <Show when={props.task.disk_usage_bytes > 0}>
              <span>·</span>
              <span class="mono">+{formatMB(props.task.disk_usage_bytes)}</span>
            </Show>
          }
        >
          {props.trailing}
        </Show>
      </span>
    </div>
  );
}

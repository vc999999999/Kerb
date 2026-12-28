import { For } from "solid-js";

export function TextSwapButton(props: {
  text: string;
  allLabels: string[];
  class?: string;
  disabled?: boolean;
  title?: string;
  type?: "button" | "submit";
  onClick: () => void;
}) {
  return (
    <button
      type={props.type ?? "button"}
      class={`btn text-swap-btn ${props.class ?? ""}`}
      disabled={props.disabled}
      title={props.title}
      onClick={() => props.onClick()}
    >
      <span class="text-swap-grid">
        <For each={props.allLabels}>
          {(label) => (
            <span class="text-swap-sizer" aria-hidden="true">
              {label}
            </span>
          )}
        </For>
        <For each={props.allLabels}>
          {(label) => (
            <span
              class={`text-swap-item ${props.text === label ? "active" : ""}`}
              aria-hidden={props.text !== label}
            >
              {label}
            </span>
          )}
        </For>
      </span>
    </button>
  );
}

import { createEffect, createSignal, on, onCleanup } from "solid-js";

export function RollingNumber(props: { value: number | string; class?: string }) {
  const text = () => String(props.value);
  const [prev, setPrev] = createSignal<string | null>(null);
  let innerRef: HTMLSpanElement | undefined;
  let lastValue = text();
  let clearTimer: number | undefined;

  createEffect(
    on(
      text,
      (next) => {
        if (next === lastValue) return;
        const oldVal = lastValue;
        lastValue = next;
        const oldNum = Number(oldVal);
        const nextNum = Number(next);
        const direction =
          !Number.isNaN(oldNum) && !Number.isNaN(nextNum) && nextNum < oldNum
            ? "rolling-down"
            : "rolling-up";

        setPrev(oldVal);
        if (innerRef) {
          innerRef.classList.remove("rolling-up", "rolling-down");
          void innerRef.offsetWidth;
          innerRef.classList.add(direction);
        }
        if (clearTimer !== undefined) window.clearTimeout(clearTimer);
        clearTimer = window.setTimeout(() => {
          setPrev(null);
          innerRef?.classList.remove("rolling-up", "rolling-down");
        }, 360);
      },
      { defer: true },
    ),
  );

  onCleanup(() => {
    if (clearTimer !== undefined) window.clearTimeout(clearTimer);
  });

  return (
    <span class={`rolling-num ${props.class ?? ""}`}>
      <span
        ref={innerRef}
        class="rolling-num-inner"
        data-prev={prev() ?? ""}
      >
        {text()}
      </span>
    </span>
  );
}

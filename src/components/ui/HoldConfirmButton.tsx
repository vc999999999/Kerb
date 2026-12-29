import { createSignal, onCleanup } from "solid-js";

export function HoldConfirmButton(props: {
  label: string;
  holdingLabel?: string;
  durationMs?: number;
  class?: string;
  disabled?: boolean;
  title?: string;
  onConfirm: () => void | Promise<void>;
}) {
  const duration = () => props.durationMs ?? 1200;
  const [holding, setHolding] = createSignal(false);
  const [done, setDone] = createSignal(false);
  let timer: number | undefined;

  const cancel = () => {
    if (timer !== undefined) {
      window.clearTimeout(timer);
      timer = undefined;
    }
    setHolding(false);
  };

  const start = (e: PointerEvent) => {
    if (props.disabled || e.button !== 0) return;
    cancel();
    setDone(false);
    setHolding(true);
    const reduced = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    timer = window.setTimeout(() => {
      timer = undefined;
      setHolding(false);
      setDone(true);
      void props.onConfirm();
      window.setTimeout(() => setDone(false), 600);
    }, reduced ? 280 : duration());
  };

  onCleanup(cancel);

  return (
    <button
      type="button"
      class={`hold-btn ${props.class ?? ""} ${holding() ? "is-holding" : ""}`}
      disabled={props.disabled}
      title={props.title ?? "Hold 1.2s to confirm"}
      style={{ "--hold-duration": `${duration()}ms` }}
      onPointerDown={start}
      onPointerUp={cancel}
      onPointerLeave={cancel}
      onPointerCancel={cancel}
      onKeyDown={(e) => {
        if ((e.key === "Enter" || e.key === " ") && !e.repeat && !props.disabled) {
          e.preventDefault();
          cancel();
          setHolding(true);
          timer = window.setTimeout(() => {
            timer = undefined;
            setHolding(false);
            void props.onConfirm();
          }, duration());
        }
      }}
      onKeyUp={(e) => {
        if (e.key === "Enter" || e.key === " ") cancel();
      }}
    >
      <span class="hold-fill" aria-hidden="true" />
      <span class="hold-label">
        {done() ? "Confirmed" : holding() ? (props.holdingLabel ?? "Keep holding…") : props.label}
      </span>
    </button>
  );
}

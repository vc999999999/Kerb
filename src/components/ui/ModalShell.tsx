import { Show, type JSX } from "solid-js";
import { t } from "../../i18n";

export function ModalShell(props: {
  open: boolean;
  onClose: () => void;
  title: JSX.Element;
  class?: string;
  width?: string;
  headerActions?: JSX.Element;
  footer?: JSX.Element;
  closeLabel?: string;
  children: JSX.Element;
}) {
  return (
    <Show when={props.open}>
      <div class="modal-backdrop" onClick={props.onClose}>
        <div
          class={`modal ${props.class ?? ""}`.trim()}
          style={props.width ? { width: props.width } : undefined}
          onClick={(e) => e.stopPropagation()}
        >
          <div class="modal-header">
            <span class="modal-title">{props.title}</span>
            <div style={{ display: "flex", "align-items": "center", gap: "8px" }}>
              {props.headerActions}
              <button type="button" class="btn ghost sm" onClick={props.onClose}>
                {props.closeLabel ?? t("Close", "关闭")} <span class="kbd">ESC</span>
              </button>
            </div>
          </div>
          {props.children}
          <Show when={props.footer}>
            <div class="modal-footer">{props.footer}</div>
          </Show>
        </div>
      </div>
    </Show>
  );
}

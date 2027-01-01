import { Show } from "solid-js";
import { t } from "../../i18n";
import { appStore, setAppStore } from "../../store/appStore";
import { PhIcon } from "../ui/PhIcon";

export function TaskActions(props: { taskId: string; discardTitle: string }) {
  return (
    <>
      <Show when={appStore.taskDetails[props.taskId]?.checkpoints.length}>
        <button
          type="button"
          class="btn ghost sm"
          onClick={() => setAppStore("checkpointModalTaskId", props.taskId)}
          title={t("Rollback to checkpoint (B)", "回滚到检查点 (B)")}
        >
          <PhIcon name="rollback" size={13.5} class="ph-anim-ccw" />
          <span>{t("Rollback", "回滚")}</span>
          <span class="kbd">B</span>
        </button>
      </Show>
      <button
        type="button"
        class="btn ghost sm"
        onClick={() =>
          setAppStore({
            discardConfirmTaskId: props.taskId,
            discardForceArmed: false,
            discardConfirmBusy: false,
          })
        }
        title={props.discardTitle}
      >
        <PhIcon name="trash" size={13.5} class="ph-anim-wiggle" />
        <span>{t("Discard", "丢弃")}</span>
        <span class="kbd">X</span>
      </button>
    </>
  );
}

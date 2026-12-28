import { createEffect, createSignal, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import {
  appStore,
  closeMergeModal,
  confirmMergeTask,
  projectById,
  selectTask,
} from "../store/appStore";
import { formatMB, type MergeSafetyStatus } from "../types/protocol";

function CheckLine(props: { ok: boolean; label: string }) {
  return (
    <div
      class="check-row"
      style={{ color: props.ok ? "var(--sig-done)" : "var(--sig-quota)" }}
    >
      <span>{props.ok ? "[✓]" : "[!]"}</span>
      <span>{props.label}</span>
    </div>
  );
}

export function MergeSafetyModal() {
  const [status, setStatus] = createSignal<MergeSafetyStatus | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [merging, setMerging] = createSignal(false);
  const [errorMsg, setErrorMsg] = createSignal<string | null>(null);

  const target = () =>
    appStore.mergeModalTaskId
      ? appStore.tasks.find((t) => t.id === appStore.mergeModalTaskId) ?? null
      : null;

  createEffect(() => {
    const t = target();
    if (!t) {
      setStatus(null);
      setErrorMsg(null);
      return;
    }
    setLoading(true);
    setErrorMsg(null);
    void kerbApi
      .getMergeSafety(t.id)
      .then((res) => setStatus(res))
      .catch((err) =>
        setErrorMsg(err instanceof Error ? err.message : String(err)),
      )
      .finally(() => setLoading(false));
  });

  const handleConfirm = async (taskId: string) => {
    setMerging(true);
    setErrorMsg(null);
    try {
      await confirmMergeTask(taskId);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      const latestTask = appStore.tasks.find((t) => t.id === taskId);
      if (msg.includes("合并冲突") || latestTask?.state === "blocked") {
        closeMergeModal();
        void selectTask(taskId);
        return;
      }
      setErrorMsg(msg);
    } finally {
      setMerging(false);
    }
  };

  return (
    <Show when={target()}>
      {(task) => (
        <div
          class="modal-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) closeMergeModal();
          }}
        >
          <div class="modal">
            <div
              class="mono"
              style={{ "font-weight": "700", color: "var(--sig-done)" }}
            >
              [SAFE MERGE &amp; WORKTREE RECYCLE]
            </div>
            <div style={{ "font-size": "12.5px", color: "var(--text-secondary)" }}>
              {status()?.is_direct_checkout
                ? "直连主目录模式：代码改动已位于主仓库工作区，确认后将仅标记任务已合入（绝不删除主仓库目录）："
                : status()?.is_real_worktree
                  ? "真实 Worktree 模式：点击确认将先自动提交改动并合入 "
                  : "演示模式：确认后将模拟合并回 "}
              <Show when={!status()?.is_direct_checkout}>
                <span class="mono">
                  {projectById(task().project_id)?.default_branch ?? "main"}
                </span>{" "}
                并校验以下 5 条安全判据（预计释放{" "}
                <span class="mono">
                  {formatMB(status()?.disk_usage_bytes ?? task().disk_usage_bytes)}
                </span>
                ）：
              </Show>
            </div>

            <Show
              when={!loading() && status()}
              fallback={
                <div class="mono" style={{ "font-size": "11.5px", color: "var(--text-muted)" }}>
                  正在执行 5 条件安全检查...
                </div>
              }
            >
              {(s) => (
                <div style={{ display: "flex", "flex-direction": "column", gap: "6px" }}>
                  <CheckLine
                    ok={s().report.managed_by_kerb}
                    label="该 Worktree 由 Kerb 创建并受托管"
                  />
                  <CheckLine
                    ok={s().report.clean_working_tree}
                    label={
                      s().report.clean_working_tree
                        ? "工作区无未提交脏改动 (git status clean)"
                        : "工作区有待提交改动（确认合并时将自动提交）"
                    }
                  />
                  <CheckLine
                    ok={s().report.merged_or_pushed}
                    label={
                      s().report.merged_or_pushed
                        ? "分支提交已合入目标主分支"
                        : "将在合并成功后复验已合入主分支"
                    }
                  />
                  <CheckLine
                    ok={s().report.no_running_processes}
                    label="Worktree 内无残留运行子进程"
                  />
                  <CheckLine
                    ok={s().report.not_locked}
                    label="Worktree 未被锁定"
                  />
                </div>
              )}
            </Show>

            <Show when={errorMsg()}>
              <div
                class="mono"
                style={{ "font-size": "11.5px", color: "var(--sig-blocked)" }}
              >
                ERR: {errorMsg()}
              </div>
            </Show>

            <div
              style={{
                display: "flex",
                "justify-content": "flex-end",
                gap: "8px",
                "margin-top": "4px",
              }}
            >
              <button class="btn ghost" disabled={merging()} onClick={closeMergeModal}>
                取消
              </button>
              <button
                class="btn done"
                disabled={merging()}
                onClick={() => void handleConfirm(task().id)}
              >
                {merging()
                  ? "处理中..."
                  : status()?.is_direct_checkout
                    ? "确认标记已合入"
                    : "确认合并并回收 Worktree"}
              </button>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

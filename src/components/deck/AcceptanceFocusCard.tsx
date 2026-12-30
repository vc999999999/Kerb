import { MoreHorizontal } from "lucide-solid";
import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { kerbApi } from "../../api/kerb";
import { t } from "../../i18n";
import {
  appStore,
  getLatestAcceptance,
  mergeAcceptanceTask,
  openDiffDrawer,
  projectById,
  projectName,
  sendMessageToTask,
  setAppStore,
  showActionError,
} from "../../store/appStore";
import {
  formatMB,
  type DiffLineItem,
  type MergeSafetyStatus,
  type Task,
} from "../../types/protocol";
import { AgentIcon, agentDisplayName } from "../ui/AgentIcon";
import { LaunchButton, type LaunchState } from "../ui/LaunchButton";
import { PhIcon } from "../ui/PhIcon";

function testBadge(status: string, label?: string): { text: string; cls: string } {
  if (status === "passed") return { text: label || t("Tests Passed", "测试通过"), cls: "passed" };
  if (status === "failed") return { text: label || t("Tests Failed", "测试失败"), cls: "failed" };
  return { text: label || t("No Tests", "无测试"), cls: "none" };
}

function pickPreviewLines(lines: DiffLineItem[], max = 7): DiffLineItem[] {
  const changed = lines.filter((l) => l.kind === "add" || l.kind === "del");
  if (changed.length === 0) {
    return lines.slice(0, max);
  }
  const firstIdx = lines.findIndex((l) => l.kind === "add" || l.kind === "del");
  const start = Math.max(0, firstIdx - 1);
  return lines.slice(start, start + max);
}

export function AcceptanceFocusCard(props: { task: Task; embedded?: boolean }) {
  const [mergeSafety, setMergeSafety] = createSignal<MergeSafetyStatus | null>(null);
  const [merging, setMerging] = createSignal(false);
  const [mergeState, setMergeState] = createSignal<LaunchState>("idle");
  const [mergeError, setMergeError] = createSignal<string | null>(null);
  const [filesExpanded, setFilesExpanded] = createSignal(false);
  const [escapeMenuOpen, setEscapeMenuOpen] = createSignal(false);
  const [exportedNotice, setExportedNotice] = createSignal(false);
  let menuRef: HTMLDivElement | undefined;
  let mergeResetTimer: number | undefined;

  onCleanup(() => {
    if (mergeResetTimer !== undefined) window.clearTimeout(mergeResetTimer);
  });

  createEffect(() => {
    void props.task.id;
    setMergeError(null);
    setMergeState("idle");
    setFilesExpanded(false);
    setEscapeMenuOpen(false);
    setExportedNotice(false);
    if (mergeResetTimer !== undefined) {
      window.clearTimeout(mergeResetTimer);
      mergeResetTimer = undefined;
    }
  });

  createEffect(() => {
    const tid = props.task.id;
    let cancelled = false;
    void kerbApi
      .getMergeSafety(tid)
      .then((res) => {
        if (!cancelled) setMergeSafety(res);
      })
      .catch((err) => {
        if (!cancelled) setMergeError(err instanceof Error ? err.message : String(err));
      });
    return () => {
      cancelled = true;
    };
  });

  createEffect(() => {
    if (!escapeMenuOpen()) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef && !menuRef.contains(e.target as Node | null)) {
        setEscapeMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onDown);
    onCleanup(() => window.removeEventListener("mousedown", onDown));
  });

  const acc = () => getLatestAcceptance(props.task.id);
  const checkpoints = () => appStore.taskDetails[props.task.id]?.checkpoints ?? [];
  const targetBranch = () => projectById(props.task.project_id)?.default_branch ?? "main";
  const isLocalDir = () => props.task.branch_name === "local";

  const canMerge = () => {
    const s = mergeSafety();
    if (!s) return true;
    return (
      s.report.managed_by_kerb &&
      s.report.no_running_processes &&
      s.report.not_locked
    );
  };

  const mergeLabel = () => {
    if (isLocalDir()) return t("Mark Done", "标记完成");
    if (mergeSafety()?.is_direct_checkout) return t("Mark Merged", "标记已合并");
    if (appStore.mode === "demo") return t("Simulate Merge", "模拟合并");
    return t(`Merge to ${targetBranch()}`, `合并到 ${targetBranch()}`);
  };

  const badge = () => testBadge(acc()?.test_status ?? "none", acc()?.test_label);

  const changedFiles = () => acc()?.changed_files ?? [];
  const visibleFiles = () =>
    filesExpanded() ? changedFiles() : changedFiles().slice(0, 5);
  const hiddenCount = () => Math.max(0, changedFiles().length - 5);

  const diffPreview = createMemo(() => {
    const files = acc()?.diff_files ?? [];
    const target = files.find((f) => !f.is_binary && f.lines.length > 0);
    if (!target) return null;
    return {
      path: target.path,
      lines: pickPreviewLines(target.lines, 7),
    };
  });

  const handleMerge = async () => {
    if (merging() || !canMerge()) return;
    setMerging(true);
    setMergeState("loading");
    setMergeError(null);
    try {
      await mergeAcceptanceTask(props.task.id);
      setMergeState("done");
      if (mergeResetTimer !== undefined) window.clearTimeout(mergeResetTimer);
      mergeResetTimer = window.setTimeout(() => setMergeState("idle"), 650);
    } catch (err) {
      setMergeState("idle");
      const msg = err instanceof Error ? err.message : String(err);
      if (!msg.includes("合并冲突")) setMergeError(msg);
    } finally {
      setMerging(false);
    }
  };

  const handleOpenExternal = async (
    target: "cursor" | "vscode" | "zed" | "terminal" | "finder",
  ) => {
    setEscapeMenuOpen(false);
    try {
      await kerbApi.openTaskWorkspace(props.task.id, target);
    } catch (err) {
      showActionError(err);
    }
  };

  const handleExportJson = () => {
    setEscapeMenuOpen(false);
    const detail = appStore.taskDetails[props.task.id];
    const payload = {
      exported_at: new Date().toISOString(),
      task: props.task,
      events: detail?.events ?? [],
      checkpoints: detail?.checkpoints ?? [],
    };
    const blob = new Blob([JSON.stringify(payload, null, 2)], {
      type: "application/json",
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `kerb-blackbox-${props.task.id.slice(0, 8)}.json`;
    a.click();
    URL.revokeObjectURL(url);
    setExportedNotice(true);
    window.setTimeout(() => setExportedNotice(false), 2200);
  };

  return (
    <article class={`focus-card acceptance ${props.embedded ? "embedded" : ""}`}>
      <div class="focus-card-top">
        <div class="focus-top-badges">
          <span class="focus-tag ready">
            <span class="pill-dot ready" />
            <span>{t("READY", "待验收")}</span>
          </span>
          <span class={`focus-test-badge ${badge().cls}`}>{badge().text}</span>
        </div>
        <span class="focus-meta-right">
          <span class="meta-agent">
            <AgentIcon kind={props.task.adapter_kind} size={12} />
            <span>{agentDisplayName(props.task.adapter_kind)}</span>
          </span>
          <span>·</span>
          <span>{projectName(props.task.project_id)}</span>
          <Show when={!isLocalDir()}>
            <span>·</span>
            <span class="mono">{props.task.branch_name}</span>
          </Show>
          <span>·</span>
          <span class="mono">+{formatMB(acc()?.disk_usage_bytes ?? props.task.disk_usage_bytes)}</span>
        </span>
      </div>

      <Show when={!props.embedded}>
        <h2 class="focus-card-title">{props.task.title}</h2>
      </Show>

      <p class="focus-card-summary">
        {acc()?.summary ?? t("Task completed and ready for review.", "任务已完成，等待验收。")}
      </p>

      <Show
        when={
          appStore.mode === "live" &&
          acc()?.lead_review?.verdict === "needs_more_evidence" &&
          acc()?.lead_review?.rework_note
        }
      >
        <div class="lead-review-box">
          <span>{acc()!.lead_review!.rework_note}</span>
          <button
            type="button"
            class="btn sm"
            onClick={() => {
              const note = acc()?.lead_review?.rework_note;
              if (note) {
                void sendMessageToTask(props.task.id, note).catch(showActionError);
              }
            }}
          >
            {t("Request Rework", "要求返工")}
          </button>
        </div>
      </Show>

      <Show when={changedFiles().length > 0}>
        <div class="focus-files-list">
          <For each={visibleFiles()}>
            {(f, idx) => (
              <button
                type="button"
                class="focus-file-row"
                onClick={() => void openDiffDrawer(props.task.id, idx())}
              >
                <span class="mono focus-file-path">{f.path}</span>
                <span class="mono focus-file-stats">
                  <span class="stat-add">+{f.added}</span>
                  <span class="stat-del">-{f.deleted}</span>
                </span>
              </button>
            )}
          </For>
          <Show when={!filesExpanded() && hiddenCount() > 0}>
            <button
              type="button"
              class="focus-file-more"
              onClick={() => setFilesExpanded(true)}
            >
              +{hiddenCount()} {t("more files", "个更多文件")}
            </button>
          </Show>
        </div>
      </Show>

      <Show when={diffPreview()}>
        {(preview) => (
          <div
            class="focus-diff-preview"
            role="button"
            tabIndex={0}
            title={t("Click or press D to open full Diff", "点击或按 D 打开完整 Diff")}
            onClick={() => void openDiffDrawer(props.task.id, 0)}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                void openDiffDrawer(props.task.id, 0);
              }
            }}
          >
            <div class="focus-diff-head">
              <span class="mono">{preview().path}</span>
              <span>{t("Press D for full diff", "按 D 查看完整 Diff")}</span>
            </div>
            <div class="focus-diff-lines">
              <For each={preview().lines}>
                {(line) => (
                  <div class={`focus-diff-line ${line.kind}`}>
                    <span class="focus-diff-num">{line.num}</span>
                    <span class="focus-diff-code">{line.text}</span>
                  </div>
                )}
              </For>
            </div>
          </div>
        )}
      </Show>

      <Show when={mergeError()}>
        <div class="composer-inline-error" role="alert">
          {mergeError()}
        </div>
      </Show>

      <Show when={exportedNotice()}>
        <div class="composer-inline-notice">{t("Exported events JSON", "已导出事件 JSON")}</div>
      </Show>

      <div class="focus-card-actions">
        <div class="focus-actions-main">
          <LaunchButton
            variant="merge"
            size="sm"
            state={mergeState()}
            label={mergeLabel()}
            loadingLabels={
              isLocalDir()
                ? [t("Finalizing…", "收尾中…"), t("Closing slot…", "回收槽位…")]
                : [
                    t("Checking gate…", "校验门禁…"),
                    t("Merging branch…", "合并分支中…"),
                    t("Reclaiming slot…", "回收槽位…"),
                  ]
            }
            doneLabel={isLocalDir() ? t("Done", "已完成") : t("Merged", "已合入")}
            kbd="M"
            disabled={!canMerge()}
            onClick={() => void handleMerge()}
          />

          <Show when={!isLocalDir()}>
            <button
              type="button"
              class="btn sm"
              onClick={() => void openDiffDrawer(props.task.id, 0)}
            >
              <PhIcon name="git-diff" size={13.5} class="ph-anim-nudge" />
              <span>{t("Diff", "查看差异")}</span>
              <span class="kbd">D</span>
            </button>
          </Show>
        </div>

        <div class="focus-actions-util">
          <Show when={checkpoints().length > 0}>
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => setAppStore("checkpointModalTaskId", props.task.id)}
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
            onClick={() => setAppStore("discardConfirmTaskId", props.task.id)}
            title={t("Discard changes (X)", "丢弃改动 (X)")}
          >
            <PhIcon name="trash" size={13.5} class="ph-anim-wiggle" />
            <span>{t("Discard", "丢弃")}</span>
            <span class="kbd">X</span>
          </button>

          <div class="more-menu-wrap" ref={menuRef}>
            <button
              type="button"
              class="btn ghost icon-btn"
              title={t("More", "更多")}
              aria-label={t("More options", "更多选项")}
              onClick={() => setEscapeMenuOpen((v) => !v)}
            >
              <MoreHorizontal size={15} strokeWidth={2} aria-hidden="true" />
            </button>
            <Show when={escapeMenuOpen()}>
              <div class="more-menu-popover escape-popover">
                <Show when={appStore.mode === "live"}>
                  <div class="menu-label">{t("Open Worktree", "打开 Worktree")}</div>
                  <button type="button" class="menu-item" onClick={() => void handleOpenExternal("cursor")}>
                    Cursor
                  </button>
                  <button type="button" class="menu-item" onClick={() => void handleOpenExternal("vscode")}>
                    VS Code
                  </button>
                  <button type="button" class="menu-item" onClick={() => void handleOpenExternal("zed")}>
                    Zed
                  </button>
                  <button type="button" class="menu-item" onClick={() => void handleOpenExternal("terminal")}>
                    Terminal
                  </button>
                  <button type="button" class="menu-item" onClick={() => void handleOpenExternal("finder")}>
                    Finder
                  </button>
                  <div class="menu-sep" />
                </Show>
                <button type="button" class="menu-item" onClick={handleExportJson}>
                  {t("Export Events JSON", "导出事件 JSON")}
                </button>
              </div>
            </Show>
          </div>
        </div>
      </div>
    </article>
  );
}

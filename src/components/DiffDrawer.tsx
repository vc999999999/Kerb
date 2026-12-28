import { createEffect, createSignal, For, Show } from "solid-js";
import {
  addReviewComment,
  appStore,
  closeDiffDrawer,
  getTaskDiffFiles,
  refreshLiveDiff,
  removeReviewComment,
  setAppStore,
  submitAllReviewComments,
} from "../store/appStore";
import { detectLangFromPath, highlightDiffLine } from "../utils/highlighter";

export function DiffDrawer() {
  const [draftBody, setDraftBody] = createSignal("");
  const [highlightedMap, setHighlightedMap] = createSignal<Record<string, string>>({});
  const [refreshing, setRefreshing] = createSignal(false);

  const task = () =>
    appStore.drawerTaskId
      ? appStore.tasks.find((t) => t.id === appStore.drawerTaskId) ?? null
      : null;

  const isCheckpointMode = () => appStore.drawerCheckpoint !== null;
  const isLiveMode = () => appStore.drawerLiveFiles !== null && !isCheckpointMode();

  const files = () =>
    appStore.drawerCheckpoint
      ? appStore.drawerCheckpoint.files
      : appStore.drawerLiveFiles
        ? appStore.drawerLiveFiles
        : task()
          ? getTaskDiffFiles(task()!.id)
          : [];
  const currentFile = () => files()[appStore.drawerFileIdx] ?? null;

  createEffect(() => {
    const file = currentFile();
    const theme = appStore.theme;
    if (!file || file.is_binary) {
      setHighlightedMap({});
      return;
    }
    const lang = detectLangFromPath(file.path);
    if (!lang) {
      setHighlightedMap({});
      return;
    }
    let cancelled = false;
    const cap = file.lines.slice(0, 300);
    void Promise.all(
      cap.map(async (line, idx) => {
        if (line.kind === "hunk") return null;
        const prefix = line.text.startsWith("+") || line.text.startsWith("-") || line.text.startsWith(" ")
          ? line.text[0]
          : "";
        const body = prefix ? line.text.slice(1) : line.text;
        const html = await highlightDiffLine(body, lang, theme);
        if (!html) return null;
        return [`${idx}`, `${prefix}${html}`] as const;
      }),
    ).then((pairs) => {
      if (cancelled) return;
      const next: Record<string, string> = {};
      for (const p of pairs) {
        if (p) next[p[0]] = p[1];
      }
      setHighlightedMap(next);
    });
    return () => {
      cancelled = true;
    };
  });

  const draftComments = () => {
    const t = task();
    if (!t) return [];
    return (appStore.taskDetails[t.id]?.review_comments ?? []).filter(
      (c) => c.status === "draft",
    );
  };

  const savedAtLine = (path: string, lineNum: number) =>
    draftComments().filter((c) => c.file_path === path && c.line_number === lineNum);

  const handleSave = async (path: string, lineNum: number) => {
    const t = task();
    const val = draftBody().trim();
    if (!t || !val) return;
    await addReviewComment(t.id, path, lineNum, val);
    setDraftBody("");
  };

  const handleRefreshLive = async () => {
    const t = task();
    if (!t) return;
    setRefreshing(true);
    try {
      await refreshLiveDiff(t.id);
    } catch {
      // ignore if demo task
    } finally {
      setRefreshing(false);
    }
  };

  return (
    <Show when={task()}>
      {(t) => (
        <div
          class="drawer-backdrop"
          onClick={(e) => {
            if (e.target === e.currentTarget) closeDiffDrawer();
          }}
        >
          <div class="drawer">
            <div class="drawer-head">
              <div>
                <span class="mono" style={{ "font-weight": "700" }}>
                  {isCheckpointMode()
                    ? `CHECKPOINT DIFF // ${appStore.drawerCheckpoint!.label}`
                    : isLiveMode()
                      ? `LIVE DIFF // ${t().title}`
                      : `DIFF // ${t().title}`}
                </span>
                <span
                  class="mono"
                  style={{
                    "font-size": "11px",
                    color: "var(--text-secondary)",
                    "margin-left": "8px",
                  }}
                >
                  {isCheckpointMode()
                    ? "快照对比（只读）"
                    : "Shiki 高亮 · 悬停代码行点击 [+] 添加批注"}
                </span>
              </div>
              <div style={{ display: "flex", gap: "8px", "align-items": "center" }}>
                <Show when={!isCheckpointMode()}>
                  <button
                    class="btn ghost"
                    disabled={refreshing()}
                    onClick={() => void handleRefreshLive()}
                    title="实时读取 Worktree 当前 git diff HEAD"
                  >
                    {refreshing() ? "刷新中..." : "实时 Diff"}
                  </button>
                  <button
                    class="btn danger"
                    disabled={draftComments().length === 0}
                    onClick={() => void submitAllReviewComments(t().id)}
                  >
                    打包 {draftComments().length} 条批注打回修改
                  </button>
                </Show>
                <button class="btn ghost" onClick={closeDiffDrawer}>
                  关闭 <span class="kbd">ESC</span>
                </button>
              </div>
            </div>

            <div class="drawer-tabs">
              <For each={files()}>
                {(f, idx) => (
                  <div
                    class={`drawer-tab ${idx() === appStore.drawerFileIdx ? "active" : ""}`}
                    onClick={() => {
                      setAppStore({
                        drawerFileIdx: idx(),
                        draftCommentLine: null,
                      });
                      setDraftBody("");
                    }}
                  >
                    {f.path} {f.is_binary ? "[BIN]" : `(+${f.added}/-${f.deleted})`}
                  </div>
                )}
              </For>
            </div>

            <div class="drawer-body">
              <Show
                when={currentFile()}
                fallback={
                  <div
                    class="mono"
                    style={{
                      padding: "24px",
                      color: "var(--text-muted)",
                    }}
                  >
                    {isCheckpointMode()
                      ? "该快照节点与上一个节点之间无代码差异。"
                      : "当前 Worktree 暂无未提交或新文件差异。"}
                  </div>
                }
              >
                {(file) => (
                  <Show
                    when={!file().is_binary}
                    fallback={
                      <div class="mono" style={{ padding: "24px", color: "var(--sig-quota)" }}>
                        [BINARY FILE] {file().path} — 二进制文件已自动跳过行级 Diff 渲染以保护性能。
                      </div>
                    }
                  >
                    <For each={file().lines}>
                      {(line, lineIdx) => (
                        <>
                          <div class={`diff-line ${line.kind}`}>
                            <Show when={!isCheckpointMode()} fallback={<span />}>
                              <button
                                class="diff-add-comment"
                                title="在此行添加批注"
                                onClick={() => {
                                  setAppStore("draftCommentLine", line.num);
                                  setDraftBody("");
                                }}
                              >
                                +
                              </button>
                            </Show>
                            <div class="diff-num">{line.num}</div>
                            <Show
                              when={highlightedMap()[String(lineIdx())]}
                              fallback={<div class="diff-code">{line.text}</div>}
                            >
                              {(html) => <div class="diff-code" innerHTML={html()} />}
                            </Show>
                          </div>

                          <For each={savedAtLine(file().path, line.num)}>
                            {(c) => (
                              <div class="saved-comment">
                                <div>
                                  <strong
                                    class="mono"
                                    style={{
                                      color: "var(--sig-blocked)",
                                      "font-size": "11px",
                                    }}
                                  >
                                    [LINE {c.line_number}]
                                  </strong>{" "}
                                  {c.body}
                                </div>
                                <button
                                  class="btn ghost"
                                  onClick={() => void removeReviewComment(t().id, c.id)}
                                >
                                  删除
                                </button>
                              </div>
                            )}
                          </For>

                          <Show when={appStore.draftCommentLine === line.num}>
                            <div class="inline-comment-box">
                              <textarea
                                id="commentDraftArea"
                                autofocus
                                value={draftBody()}
                                onInput={(e) => setDraftBody(e.currentTarget.value)}
                                onKeyDown={(e) => {
                                  if (
                                    (e.metaKey || e.ctrlKey) &&
                                    e.key === "Enter"
                                  ) {
                                    e.preventDefault();
                                    void handleSave(file().path, line.num);
                                  }
                                }}
                                placeholder="输入对该行的修改意见（支持 ⌘+Enter 保存，草稿实时写入 SQLite）..."
                              />
                              <div style={{ display: "flex", gap: "6px" }}>
                                <button
                                  class="btn primary"
                                  onClick={() => void handleSave(file().path, line.num)}
                                >
                                  保存批注
                                </button>
                                <button
                                  class="btn ghost"
                                  onClick={() => {
                                    setAppStore("draftCommentLine", null);
                                    setDraftBody("");
                                  }}
                                >
                                  取消
                                </button>
                              </div>
                            </div>
                          </Show>
                        </>
                      )}
                    </For>
                    <Show when={file().truncated}>
                      <div
                        class="mono"
                        style={{
                          padding: "12px 16px",
                          color: "var(--sig-quota)",
                          "border-top": "1px solid var(--border-subtle)",
                        }}
                      >
                        已省略 {file().omitted_lines || "超出阈值"} 行（单文件超过 2,000 行自动截断，可在外部编辑器查看完整文件）
                      </div>
                    </Show>
                  </Show>
                )}
              </Show>
            </div>
          </div>
        </div>
      )}
    </Show>
  );
}

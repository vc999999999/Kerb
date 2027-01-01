import { createEffect, createSignal, For, Show } from "solid-js";
import { t } from "../i18n";
import {
  addReviewComment,
  appStore,
  removeReviewComment,
  setAppStore,
  showActionError,
} from "../store/appStore";
import type { DiffFileSnapshot } from "../types/protocol";
import { detectLangFromPath, highlightDiffLine } from "../utils/highlighter";

export function InlineDiffView(props: {
  taskId: string;
  files: DiffFileSnapshot[];
  initialFileIdx?: number;
  readOnly?: boolean;
  onRefreshLive?: () => void;
  refreshing?: boolean;
  title?: string;
}) {
  const [fileIdx, setFileIdx] = createSignal(props.initialFileIdx ?? 0);
  const [draftLine, setDraftLine] = createSignal<number | null>(null);
  const [draftBody, setDraftBody] = createSignal("");
  const [highlightedMap, setHighlightedMap] = createSignal<Record<string, string>>({});

  createEffect(() => {
    if (props.initialFileIdx !== undefined) {
      setFileIdx(props.initialFileIdx);
    }
  });

  // Reset file index when task or file list shrinks
  createEffect(() => {
    const len = props.files.length;
    if (fileIdx() >= len) {
      setFileIdx(0);
      setDraftLine(null);
    }
  });

  createEffect(() => {
    // Clear draft comment on task switch
    void props.taskId;
    setDraftLine(null);
    setDraftBody("");
    setAppStore("draftCommentLine", null);
  });

  const currentFile = () => props.files[fileIdx()] ?? null;

  createEffect(() => {
    // Drop the previous file's colours first: the map is keyed by line index, so
    // leaving it in place would paint the next file with stale tokens until the
    // async highlight resolves.
    setHighlightedMap({});
    const file = currentFile();
    const theme = appStore.theme;
    if (!file || file.is_binary) {
      return;
    }
    const lang = detectLangFromPath(file.path);
    if (!lang) {
      return;
    }
    let cancelled = false;
    const cap = file.lines.slice(0, 300);
    void Promise.all(
      cap.map(async (line, idx) => {
        if (line.kind === "hunk") return null;
        const prefix =
          line.text.startsWith("+") || line.text.startsWith("-") || line.text.startsWith(" ")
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

  const draftComments = () =>
    (appStore.taskDetails[props.taskId]?.review_comments ?? []).filter(
      (c) => c.status === "draft",
    );

  const savedAtLine = (path: string, lineNum: number) =>
    draftComments().filter((c) => c.file_path === path && c.line_number === lineNum);

  const handleSave = async (path: string, lineNum: number) => {
    const val = draftBody().trim();
    if (!val) return;
    try {
      await addReviewComment(props.taskId, path, lineNum, val);
    } catch (err) {
      // Keep the draft text so a failed save costs the user nothing.
      showActionError(err);
      return;
    }
    setDraftBody("");
    setDraftLine(null);
    setAppStore("draftCommentLine", null);
  };

  return (
    <div class="inline-diff">
      <div class="diff-toolbar">
        <div style={{ display: "flex", "align-items": "center", gap: "8px" }}>
          <span style={{ "font-size": "12px", "font-weight": "600" }}>
            {props.title ?? t("Changed Files", "变更文件")}
          </span>
          <Show when={!props.readOnly && props.files.length > 0}>
            <span style={{ "font-size": "11px", color: "var(--text-muted)" }}>
              {t("Hover line number and click + to comment", "悬停行号并点击 + 添加批注")}
            </span>
          </Show>
        </div>
        <Show when={props.onRefreshLive && appStore.mode === "live"}>
          <button
            class="btn ghost sm"
            disabled={props.refreshing}
            onClick={() => props.onRefreshLive?.()}
          >
            {props.refreshing ? t("Refreshing…", "刷新中…") : t("Refresh", "刷新")}
          </button>
        </Show>
      </div>

      <Show when={props.files.length > 0}>
        <div class="drawer-tabs">
          <For each={props.files}>
            {(f, idx) => (
              <div
                class={`drawer-tab ${idx() === fileIdx() ? "active" : ""}`}
                onClick={() => {
                  setFileIdx(idx());
                  setDraftLine(null);
                  setDraftBody("");
                }}
              >
                {f.path}{" "}
                <Show
                  when={!f.is_binary}
                  fallback={<span style={{ color: "var(--text-muted)" }}>[binary]</span>}
                >
                  <span class="stat-add">+{f.added}</span>{" "}
                  <span class="stat-del">-{f.deleted}</span>
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>

      <div class="diff-lines">
        <Show
          when={currentFile()}
          fallback={
            <div style={{ padding: "20px", "font-size": "12.5px", color: "var(--text-muted)" }}>
              {props.readOnly
                ? t("No differences for this snapshot.", "该快照无差异。")
                : t("No file changes yet.", "暂无文件改动。")}
            </div>
          }
        >
          {(file) => (
            <Show
              when={!file().is_binary}
              fallback={
                <div style={{ padding: "20px", "font-size": "12.5px", color: "var(--sig-quota)" }}>
                  {t(
                    `Binary file (${file().path}); inline diff skipped.`,
                    `二进制文件（${file().path}），已跳过行级 Diff 渲染。`,
                  )}
                </div>
              }
            >
              <For each={file().lines}>
                {(line, lineIdx) => (
                  <>
                    <div class={`diff-line ${line.kind}`}>
                      <Show when={!props.readOnly} fallback={<span />}>
                        <button
                          class="diff-add-comment"
                          title="Add comment"
                          onClick={() => {
                            setDraftLine(line.num);
                            setDraftBody("");
                            setAppStore("draftCommentLine", line.num);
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

                    <Show when={!props.readOnly}>
                      <For each={savedAtLine(file().path, line.num)}>
                        {(c) => (
                          <div class="saved-comment">
                            <div>
                              <span
                                class="mono"
                                style={{
                                  color: "var(--sig-quota)",
                                  "font-size": "11px",
                                  "margin-right": "6px",
                                }}
                              >
                                L{c.line_number}
                              </span>
                              <span>{c.body}</span>
                            </div>
                            <button
                              class="btn ghost sm"
                              onClick={() =>
                                void removeReviewComment(props.taskId, c.id).catch(showActionError)
                              }
                            >
                              {t("Delete", "删除")}
                            </button>
                          </div>
                        )}
                      </For>
                    </Show>

                    <Show when={!props.readOnly && draftLine() === line.num}>
                      <div class="inline-comment-box">
                        <textarea
                          autofocus
                          value={draftBody()}
                          onInput={(e) => setDraftBody(e.currentTarget.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Escape") {
                              e.preventDefault();
                              e.stopPropagation();
                              setDraftLine(null);
                              setDraftBody("");
                              setAppStore("draftCommentLine", null);
                              return;
                            }
                            if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
                              e.preventDefault();
                              void handleSave(file().path, line.num);
                            }
                          }}
                          placeholder={t("Add review comment (⌘+Enter to save)…", "添加评审批注（⌘+Enter 保存）…")}
                        />
                        <div style={{ display: "flex", gap: "6px" }}>
                          <button
                            class="btn primary sm"
                            onClick={() => void handleSave(file().path, line.num)}
                          >
                            {t("Save", "保存")}
                          </button>
                          <button
                            class="btn ghost sm"
                            onClick={() => {
                              setDraftLine(null);
                              setDraftBody("");
                              setAppStore("draftCommentLine", null);
                            }}
                          >
                            {t("Cancel", "取消")}
                          </button>
                        </div>
                      </div>
                    </Show>
                  </>
                )}
              </For>
              <Show when={file().truncated}>
                <div
                  style={{
                    padding: "10px 14px",
                    "font-size": "12px",
                    color: "var(--sig-quota)",
                    "border-top": "1px solid var(--border-subtle)",
                  }}
                >
                  {t(
                    `Omitted ${file().omitted_lines || "extra"} lines (auto-truncated above 2,000 lines per file).`,
                    `已省略 ${file().omitted_lines || "超出阈值"} 行（单文件超过 2,000 行自动截断）。`,
                  )}
                </div>
              </Show>
            </Show>
          )}
        </Show>
      </div>
    </div>
  );
}

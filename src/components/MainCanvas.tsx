import { createEffect, createMemo, createSignal, For, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import {
  appStore,
  archiveCurrentTask,
  cancelActiveTask,
  dispatchNewTask,
  effectiveDispatchProject,
  getTaskDiffFiles,
  openDiffDrawer,
  projectName,
  retryFailedTask,
  sendMessageToTask,
  setAppStore,
  simulateAlert,
  toggleMute,
} from "../store/appStore";
import {
  formatHHMM,
  formatMB,
  type AcceptanceReadyPayload,
  type CheckpointCreatedPayload,
  type DecisionRequiredPayload,
  type DecisionResolvedPayload,
  type ReviewCommentsSentPayload,
  type ToolCallBatchPayload,
} from "../types/protocol";
import { CoordinatorView } from "./CoordinatorView";
import { AcceptanceCard } from "./cards/AcceptanceCard";
import { CheckpointCard } from "./cards/CheckpointCard";
import { DecisionCard } from "./cards/DecisionCard";
import { ToolBatchBar } from "./cards/ToolBatchBar";

export function MainCanvas() {
  const [composerText, setComposerText] = createSignal("");
  const [confirmArchive, setConfirmArchive] = createSignal<string | null>(null);
  const [loadedBlobs, setLoadedBlobs] = createSignal<Record<string, string>>({});
  const [openError, setOpenError] = createSignal<string | null>(null);

  const handleOpenExternal = async (
    taskId: string,
    target: "cursor" | "vscode" | "zed" | "terminal" | "finder",
  ) => {
    setOpenError(null);
    try {
      await kerbApi.openTaskWorkspace(taskId, target);
    } catch (err) {
      setOpenError(err instanceof Error ? err.message : String(err));
      setTimeout(() => setOpenError(null), 4000);
    }
  };

  createEffect(() => {
    const prefill = appStore.composerPrefill;
    if (prefill !== null) {
      setComposerText(prefill);
      setAppStore("composerPrefill", null);
      queueMicrotask(() => document.getElementById("composerInput")?.focus());
    }
  });

  const loadOffloadedBlob = async (eventId: string, blobPath: string) => {
    try {
      const raw = await kerbApi.readEventBlob(blobPath);
      setLoadedBlobs((prev) => ({ ...prev, [eventId]: raw }));
    } catch (err) {
      setLoadedBlobs((prev) => ({
        ...prev,
        [eventId]: `读取失败: ${err instanceof Error ? err.message : String(err)}`,
      }));
    }
  };

  const isCoordinator = () => appStore.activeId === "coordinator";
  const activeTask = () =>
    appStore.tasks.find((t) => t.id === appStore.activeId) ?? null;
  const detail = () =>
    activeTask() ? appStore.taskDetails[activeTask()!.id] ?? null : null;

  const resolvedByCardId = createMemo(() => {
    const map = new Map<
      string,
      { timestamp: string; payload: DecisionResolvedPayload }
    >();
    const d = detail();
    if (!d) return map;
    for (const ev of d.events) {
      if (ev.kind === "decision_resolved") {
        const p = ev.payload as unknown as DecisionResolvedPayload;
        if (p?.card_id) {
          map.set(p.card_id, { timestamp: ev.timestamp, payload: p });
        }
      }
    }
    return map;
  });

  const quotaPct = () => {
    const t = activeTask();
    if (!t || t.quota_disk_limit_bytes <= 0) return 0;
    return Math.min(
      100,
      Math.round((t.disk_usage_bytes / t.quota_disk_limit_bytes) * 100),
    );
  };

  const hasDiff = () => {
    const t = activeTask();
    return t ? getTaskDiffFiles(t.id).length > 0 : false;
  };

  const handleSubmit = async () => {
    const val = composerText().trim();
    if (!val) return;
    setComposerText("");
    if (isCoordinator()) {
      await dispatchNewTask(val);
    } else if (activeTask()) {
      await sendMessageToTask(activeTask()!.id, val);
    }
  };

  return (
    <main class="main">
      <Show
        when={!isCoordinator() && activeTask()}
        fallback={<CoordinatorView />}
      >
        {(task) => (
          <>
            <div class="canvas-header">
              <div class="canvas-title-wrap">
                <div class="canvas-title">
                  <span>{task().title}</span>
                  <span
                    class={`pill ${task().blocked_kind === "quota" ? "quota" : task().state}`}
                  >
                    {task().state}
                  </span>
                </div>
                <div class="canvas-sub">
                  <span>repo: {projectName(task().project_id)}</span>
                  <span>
                    {appStore.projects.find((p) => p.id === task().project_id)?.repo_path === task().worktree_path
                      ? "mode: DIRECT (主目录)"
                      : `wt: ${task().worktree_path}`}
                  </span>
                  <span>branch: {task().branch_name}</span>
                  <span>
                    quota: {formatMB(task().disk_usage_bytes)}/
                    {formatMB(task().quota_disk_limit_bytes)} ({quotaPct()}%)
                  </span>
                  <Show when={openError()}>
                    <span style={{ color: "var(--sig-blocked)" }}>{openError()}</span>
                  </Show>
                </div>
              </div>
              <div class="canvas-actions">
                <select
                  class="btn ghost"
                  style={{ "padding-right": "6px", cursor: "pointer" }}
                  value=""
                  title="一键逃生舱：在外部 IDE、终端或 Finder 中打开当前任务目录"
                  onChange={(e) => {
                    const val = e.currentTarget.value as
                      | "cursor"
                      | "vscode"
                      | "zed"
                      | "terminal"
                      | "finder"
                      | "";
                    e.currentTarget.value = "";
                    if (val) void handleOpenExternal(task().id, val);
                  }}
                >
                  <option value="" disabled>
                    打开目录 ▾
                  </option>
                  <option value="cursor">在 Cursor 打开</option>
                  <option value="vscode">在 VS Code 打开</option>
                  <option value="zed">在 Zed 打开</option>
                  <option value="terminal">在 Terminal 打开</option>
                  <option value="finder">在 Finder 显示</option>
                </select>
                <button
                  class="btn"
                  onClick={() => void openDiffDrawer(task().id, 0)}
                  title={hasDiff() ? "打开验收 Diff" : "尝试实时读取 Worktree diff"}
                >
                  查看 Diff <span class="kbd">D</span>
                </button>
                <button
                  class="btn ghost"
                  onClick={() => void toggleMute(task().id)}
                >
                  {task().muted ? "已静音" : "静音"}
                </button>
                <Show
                  when={
                    task().state === "running" ||
                    task().state === "blocked" ||
                    task().state === "reviewing"
                  }
                >
                  <button
                    class="btn danger"
                    onClick={() => void cancelActiveTask(task().id)}
                    title="中止正在执行的 ACP 子进程"
                  >
                    中止
                  </button>
                </Show>
                <Show when={task().state === "failed"}>
                  <button
                    class="btn primary"
                    onClick={() => void retryFailedTask(task().id)}
                    title="重新启动或续跑该任务的执行回合"
                  >
                    {task().session_id || task().stage.includes("重启中断")
                      ? "恢复继续"
                      : "重试"}
                  </button>
                </Show>
                <Show
                  when={
                    task().state !== "merged" && task().state !== "archived"
                  }
                >
                  <Show
                    when={confirmArchive() === task().id}
                    fallback={
                      <button
                        class="btn ghost"
                        onClick={() => setConfirmArchive(task().id)}
                      >
                        归档
                      </button>
                    }
                  >
                    <button
                      class="btn danger"
                      onClick={() => {
                        setConfirmArchive(null);
                        void archiveCurrentTask(task().id);
                      }}
                    >
                      确认归档
                    </button>
                    <button
                      class="btn ghost"
                      onClick={() => setConfirmArchive(null)}
                    >
                      取消
                    </button>
                  </Show>
                </Show>
                <button
                  class="btn ghost"
                  onClick={() => void simulateAlert("done", task().id)}
                  title="模拟任务进入 done（验证不会弹 Toast 打扰）"
                >
                  模拟完成
                </button>
              </div>
            </div>

            <div class="stream">
              <div class="stream-inner">
                <Show
                  when={detail()}
                  fallback={
                    <div class="mono" style={{ color: "var(--text-muted)" }}>
                      正在读取 SQLite 事件流...
                    </div>
                  }
                >
                  {(d) => (
                    <For each={d().events}>
                      {(ev, eventIdx) => {
                        if (ev.kind === "tool_call_batch") {
                          return (
                            <ToolBatchBar
                              payload={
                                ev.payload as unknown as ToolCallBatchPayload
                              }
                            />
                          );
                        }
                        if (ev.kind === "checkpoint_created") {
                          const cpIdx = () =>
                            d()
                              .events.slice(0, eventIdx() + 1)
                              .filter((e) => e.kind === "checkpoint_created")
                              .length;
                          return (
                            <CheckpointCard
                              taskId={task().id}
                              index={cpIdx()}
                              payload={
                                ev.payload as unknown as CheckpointCreatedPayload
                              }
                            />
                          );
                        }
                          if (
                            ev.kind === "decision_required" ||
                            ev.kind === "error"
                          ) {
                            const p =
                              ev.payload as unknown as DecisionRequiredPayload;
                            const resolved = () =>
                              resolvedByCardId().get(p.card_id);
                            return (
                              <DecisionCard
                                taskId={task().id}
                                timestamp={ev.timestamp}
                                payload={p}
                                resolved={resolved()}
                              />
                            );
                          }
                          if (ev.kind === "decision_resolved") {
                            return null;
                          }
                          if (ev.kind === "acceptance_ready") {
                            return (
                              <AcceptanceCard
                                taskId={task().id}
                                branchName={task().branch_name}
                                payload={
                                  ev.payload as unknown as AcceptanceReadyPayload
                                }
                              />
                            );
                          }
                          if (ev.kind === "review_comments_sent") {
                            const p =
                              ev.payload as unknown as ReviewCommentsSentPayload;
                            const text = () =>
                              (p.comments ?? [])
                                .map((c) => `• ${c.path}:${c.line} — ${c.body}`)
                                .join("\n");
                            return (
                              <div class="card user-msg">
                                <div class="card-banner">
                                  <span>
                                    REVIEW COMMENTS SENT // 已打回修改
                                  </span>
                                  <span>{formatHHMM(ev.timestamp)}</span>
                                </div>
                                <div class="card-body">
                                  <pre class="code-box">{text()}</pre>
                                </div>
                              </div>
                            );
                          }
                          if (ev.kind === "crash_recovered") {
                            const prevState = String(ev.payload.previous_state ?? "running");
                            const reason = String(ev.payload.reason ?? "应用重启中断 · 待恢复");
                            const sess = typeof ev.payload.session_id === "string"
                              ? ev.payload.session_id
                              : null;
                            return (
                              <div class="card decision quota">
                                <div class="card-banner">
                                  <span>CRASH RECOVERED // 应用重启恢复</span>
                                  <span>{formatHHMM(ev.timestamp)}</span>
                                </div>
                                <div class="card-body">
                                  <p class="card-summary">
                                    {reason}（原状态：{prevState}
                                    {sess ? ` · 会话锚点：${sess}` : ""}）
                                  </p>
                                  <div class="card-actions">
                                    <button
                                      class="btn primary"
                                      onClick={() => void retryFailedTask(task().id)}
                                    >
                                      一键恢复
                                    </button>
                                  </div>
                                </div>
                              </div>
                            );
                          }
                          if (ev.kind === "conflict_detected") {
                            const branch = String(ev.payload.target_branch ?? "main");
                            const conflictFiles = (
                              (ev.payload.conflict_files as string[] | undefined) ?? []
                            ).join("、");
                            return (
                              <div class="card decision">
                                <div class="card-banner">
                                  <span>CONFLICT DETECTED // 合入冲突</span>
                                  <span>{formatHHMM(ev.timestamp)}</span>
                                </div>
                                <div class="card-body">
                                  <p class="card-summary">
                                    合入 `{branch}` 检测到冲突文件：{conflictFiles || "未知"}（已自动中止合入保持主分支干净）。
                                  </p>
                                </div>
                              </div>
                            );
                          }
                          if (ev.kind === "blob_offloaded") {
                            const blobPath = String(ev.payload.blob_path ?? "");
                            const byteSize = Number(ev.payload.byte_size ?? 0);
                            const loaded = () => loadedBlobs()[ev.event_id];
                            return (
                              <div class="noise-bar">
                                <div class="noise-head">
                                  <span>
                                    [BLOB OFFLOADED] 外置大日志 ({Math.round(byteSize / 1024)} KB) · {blobPath}
                                  </span>
                                  <Show when={loaded() === undefined && blobPath}>
                                    <button
                                      class="btn ghost"
                                      style={{ padding: "2px 8px", "font-size": "10.5px" }}
                                      onClick={() => void loadOffloadedBlob(ev.event_id, blobPath)}
                                    >
                                      按需加载磁盘日志
                                    </button>
                                  </Show>
                                </div>
                                <Show when={loaded() !== undefined}>
                                  <div class="noise-body">
                                    <pre class="code-box" style={{ "max-height": "220px", overflow: "auto" }}>
                                      {loaded()}
                                    </pre>
                                  </div>
                                </Show>
                              </div>
                            );
                          }
                          if (ev.kind === "message") {
                            const role = String(ev.payload.role ?? "user");
                            const text = String(ev.payload.text ?? "");
                            return (
                              <div
                                class={`card ${role === "user" ? "user-msg" : ""}`}
                              >
                                <div class="card-banner">
                                  <span>
                                    {role === "user" ? "YOU // 补充指令" : "TASK"}
                                  </span>
                                  <span>{formatHHMM(ev.timestamp)}</span>
                                </div>
                                <div class="card-body">
                                  <p class="card-summary">{text}</p>
                                </div>
                              </div>
                            );
                          }
                          return (
                            <div class="card resolved">
                              <span>
                                [{ev.kind.toUpperCase()}]{" "}
                                {JSON.stringify(ev.payload)}
                              </span>
                              <span>{formatHHMM(ev.timestamp)}</span>
                            </div>
                          );
                      }}
                    </For>
                  )}
                </Show>
              </div>
            </div>
          </>
        )}
      </Show>

      <div class="composer">
        <Show when={isCoordinator()}>
          <div
            class="composer-inner"
            style={{
              "margin-bottom": "6px",
              gap: "6px",
              "flex-wrap": "wrap",
            }}
          >
            <For
              each={[
                { cmd: "/bug ", label: "修 Bug" },
                { cmd: "/feat ", label: "写功能" },
                { cmd: "/refactor ", label: "重构" },
                { cmd: "/test ", label: "补单测" },
                { cmd: "/plan ", label: "智能拆解" },
              ]}
            >
              {(tpl) => (
                <button
                  class="btn ghost"
                  style={{ padding: "2px 7px", "font-size": "10.5px" }}
                  onClick={() => {
                    setComposerText((cur) => `${tpl.cmd}${cur.replace(/^\/[a-z]+\s*/, "")}`);
                    document.getElementById("composerInput")?.focus();
                  }}
                >
                  {tpl.cmd.trim()} · {tpl.label}
                </button>
              )}
            </For>
          </div>
        </Show>
        <div class="composer-inner">
          <Show when={isCoordinator() && appStore.projects.length > 1 && appStore.activeProjectId === "all"}>
            <select
              class="composer-select"
              value={effectiveDispatchProject()?.id ?? ""}
              onChange={(e) => setAppStore("dispatchProjectId", e.currentTarget.value)}
              title="选择派发目标项目（也可直接在输入框以 @项目名 开头）"
            >
              <For each={appStore.projects}>
                {(p) => <option value={p.id}>@{p.name}</option>}
              </For>
            </select>
          </Show>
          <input
            id="composerInput"
            type="text"
            value={composerText()}
            onInput={(e) => setComposerText(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.isComposing) {
                e.preventDefault();
                void handleSubmit();
              }
            }}
            placeholder={
              isCoordinator()
                ? appStore.projects.length > 1 && appStore.activeProjectId === "all"
                  ? `派发至 @${effectiveDispatchProject()?.name ?? ""}（支持 @项目名 切换、「并行推进：A；B」或「查进度」）...`
                  : "输入需求回车派发（支持「并行推进：A；B；C」拆多任务，或输入「查进度」）..."
                : `向 [${activeTask()?.title ?? ""}] 补充上下文或纠正指令...`
            }
          />
          <button class="btn primary" onClick={() => void handleSubmit()}>
            发送 <span class="kbd">↵</span>
          </button>
        </div>
      </div>
    </main>
  );
}

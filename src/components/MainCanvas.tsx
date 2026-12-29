import { createEffect, createMemo, createSignal, For, onCleanup, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import {
  appStore,
  archiveCurrentTask,
  confirmMergeTask,
  openDiffDrawer,
  projectById,
  projectName,
  retryFailedTask,
  scopedTasks,
  setAppStore,
  showActionError,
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
  type MergeSafetyStatus,
  type ReviewCommentsSentPayload,
  type Task,
  type ToolCallBatchPayload,
} from "../types/protocol";
import { AgentAskDeck } from "./AgentAskDeck";
import { AiComposer } from "./AiComposer";
import { PlanMorphCard } from "./PlanMorphCard";
import { CheckpointCard } from "./cards/CheckpointCard";
import { DecisionCard } from "./cards/DecisionCard";
import { ToolBatchBar } from "./cards/ToolBatchBar";
import { HoldConfirmButton } from "./ui/HoldConfirmButton";
import { TextSwapButton } from "./ui/TextSwapButton";

function statusLabel(task: Task): string {
  switch (task.state) {
    case "blocked":
      return task.blocked_kind === "quota"
        ? "占盘超限"
        : task.blocked_kind === "permission"
          ? "请求授权"
          : "需要你";
    case "failed":
      return "执行失败";
    case "done":
      return "待验收";
    case "running":
      return "运行中";
    case "queued":
      return "排队中";
    case "reviewing":
      return "按批注修改";
    case "merged":
      return "已合并";
    case "archived":
      return "已归档";
  }
}

export function MainCanvas() {
  const [moreOpen, setMoreOpen] = createSignal(false);
  const [openMenuOpen, setOpenMenuOpen] = createSignal(false);
  const [loadedBlobs, setLoadedBlobs] = createSignal<Record<string, string>>({});
  const [mergeSafety, setMergeSafety] = createSignal<MergeSafetyStatus | null>(null);
  const [merging, setMerging] = createSignal(false);
  const [mergedFlash, setMergedFlash] = createSignal(false);
  const [mergeError, setMergeError] = createSignal<string | null>(null);
  const [elapsedSecs, setElapsedSecs] = createSignal(0);

  let transcriptRef: HTMLDivElement | undefined;

  const activeTask = () =>
    appStore.activeId
      ? appStore.tasks.find((t) => t.id === appStore.activeId) ?? null
      : null;

  const detail = () => {
    const t = activeTask();
    return t ? appStore.taskDetails[t.id] ?? null : null;
  };

  const needsYouTasks = () =>
    scopedTasks().filter((t) => t.state === "blocked" || t.state === "failed");

  const runningCount = () =>
    scopedTasks().filter(
      (t) =>
        t.state === "running" || t.state === "queued" || t.state === "reviewing",
    ).length;

  // Reset transient per-task state on switch
  createEffect(() => {
    void activeTask()?.id;
    setMoreOpen(false);
    setOpenMenuOpen(false);
    setMergeError(null);
    setMergedFlash(false);
  });

  // Live elapsed timer for running threads (never steals focus)
  createEffect(() => {
    const t = activeTask();
    if (!t || (t.state !== "running" && t.state !== "queued" && t.state !== "reviewing")) {
      setElapsedSecs(0);
      return;
    }
    const update = () => {
      const start = Date.parse(t.updated_at || t.created_at);
      setElapsedSecs(Number.isNaN(start) ? 0 : Math.max(0, Math.floor((Date.now() - start) / 1000)));
    };
    update();
    const id = window.setInterval(update, 1000);
    onCleanup(() => window.clearInterval(id));
  });

  // Close popovers on outside click
  createEffect(() => {
    if (!moreOpen() && !openMenuOpen()) return;
    const onDocClick = (e: MouseEvent) => {
      const target = e.target as HTMLElement | null;
      if (!target?.closest(".more-menu-wrap")) {
        setMoreOpen(false);
        setOpenMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onDocClick);
    onCleanup(() => window.removeEventListener("mousedown", onDocClick));
  });

  // Silently preload 5-condition merge safety on `done` tasks
  createEffect(() => {
    const t = activeTask();
    if (!t || t.state !== "done") {
      setMergeSafety(null);
      return;
    }
    let cancelled = false;
    void kerbApi
      .getMergeSafety(t.id)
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
        if (p?.card_id) map.set(p.card_id, { timestamp: ev.timestamp, payload: p });
      }
    }
    return map;
  });

  // Filter out raw plumbing events (state_changed JSON, duplicate decision_resolved)
  const transcriptEvents = createMemo(() => {
    const d = detail();
    if (!d) return [];
    return d.events.filter(
      (ev) => ev.kind !== "state_changed" && ev.kind !== "decision_resolved",
    );
  });

  const hasUnresolvedDecision = createMemo(() => {
    const resolved = resolvedByCardId();
    return transcriptEvents().some((ev) => {
      if (ev.kind !== "decision_required" && ev.kind !== "error") return false;
      const p = ev.payload as unknown as DecisionRequiredPayload;
      return Boolean(p?.card_id && !resolved.has(p.card_id));
    });
  });

  const handleOpenExternal = async (
    taskId: string,
    target: "cursor" | "vscode" | "zed" | "terminal" | "finder",
  ) => {
    setOpenMenuOpen(false);
    try {
      await kerbApi.openTaskWorkspace(taskId, target);
    } catch (err) {
      showActionError(err);
    }
  };

  const handleMerge = async (taskId: string) => {
    setMerging(true);
    setMergeError(null);
    try {
      setMergedFlash(true);
      await confirmMergeTask(taskId);
    } catch (err) {
      setMergedFlash(false);
      const msg = err instanceof Error ? err.message : String(err);
      if (!msg.includes("合并冲突")) {
        setMergeError(msg);
      }
    } finally {
      setMerging(false);
    }
  };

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

  const canMerge = () => {
    const s = mergeSafety();
    if (!s) return true;
    return (
      s.report.managed_by_kerb &&
      s.report.no_running_processes &&
      s.report.not_locked
    );
  };

  const isRunning = (t: Task) =>
    t.state === "running" || t.state === "queued" || t.state === "reviewing";

  return (
    <main class="main">
      <Show
        when={activeTask()}
        fallback={
          <>
            <div class="home-canvas">
              <div class="home-inner">
                <Show
                  when={appStore.mode === "live" && appStore.projects.length === 0}
                  fallback={
                    <>
                      <Show when={needsYouTasks().length > 0}>
                        <AgentAskDeck tasks={needsYouTasks()} />
                      </Show>

                      <Show when={appStore.activePlanSession}>
                        <PlanMorphCard />
                      </Show>

                      <Show when={needsYouTasks().length === 0 && !appStore.activePlanSession}>
                        <div class="home-hero">
                          <h1 class="home-title">想推进什么？</h1>
                          <p class="home-sub">
                            {runningCount() > 0
                              ? `当前有 ${runningCount()} 个分身在后台静音工作。你可以继续开新任务，它们互不干扰。`
                              : "直接说一句话就开始执行；涉及多个目标时，点下方「先拆解」原地生成计划。"}
                          </p>
                          <div class="starter-row">
                            <button
                              type="button"
                              class="starter-chip"
                              onClick={() => {
                                setAppStore("homeTemplate", "bug");
                                document.getElementById("agentComposer")?.focus();
                              }}
                            >
                              修 Bug
                            </button>
                            <button
                              type="button"
                              class="starter-chip"
                              onClick={() => {
                                setAppStore("homeTemplate", "feat");
                                document.getElementById("agentComposer")?.focus();
                              }}
                            >
                              写功能
                            </button>
                            <button
                              type="button"
                              class="starter-chip"
                              onClick={() => {
                                setAppStore("homeTemplate", "refactor");
                                document.getElementById("agentComposer")?.focus();
                              }}
                            >
                              重构模块
                            </button>
                            <button
                              type="button"
                              class="starter-chip"
                              onClick={() => {
                                setAppStore("homeTemplate", "test");
                                document.getElementById("agentComposer")?.focus();
                              }}
                            >
                              补单测
                            </button>
                            <button
                              type="button"
                              class="starter-chip"
                              onClick={() => {
                                setAppStore("homePlanMode", true);
                                document.getElementById("agentComposer")?.focus();
                              }}
                            >
                              先拆解复杂需求
                            </button>
                          </div>
                        </div>
                      </Show>
                    </>
                  }
                >
                  <div class="home-hero">
                    <div class="empty-card" style={{ margin: "0 auto" }}>
                      <h1 class="empty-title">欢迎使用 Kerb</h1>
                      <p class="empty-desc">
                        当前以纯净 Live 模式启动，无任何演示数据。添加一个本地 Git 仓库后，即可在独立 Worktree 里和多个 Agent 并行协作。
                      </p>
                      <div class="cli-status-row">
                        <span class="cli-status-item">
                          <span
                            class={`proj-dot ${appStore.defaultRuntimeStatus?.opencode_available ? "live" : ""}`}
                          />
                          opencode{" "}
                          <span style={{ color: "var(--text-muted)" }}>
                            {appStore.defaultRuntimeStatus?.opencode_available ? "就绪" : "未安装"}
                          </span>
                        </span>
                        <span class="cli-status-item">
                          <span
                            class={`proj-dot ${appStore.defaultRuntimeStatus?.claude_available ? "live" : ""}`}
                          />
                          claude{" "}
                          <span style={{ color: "var(--text-muted)" }}>
                            {appStore.defaultRuntimeStatus?.claude_available ? "就绪" : "未安装"}
                          </span>
                        </span>
                        <span class="cli-status-item">
                          <span
                            class={`proj-dot ${appStore.defaultRuntimeStatus?.codex_available ? "live" : ""}`}
                          />
                          codex{" "}
                          <span style={{ color: "var(--text-muted)" }}>
                            {appStore.defaultRuntimeStatus?.codex_available ? "就绪" : "未安装"}
                          </span>
                        </span>
                      </div>
                      <div class="card-actions">
                        <button
                          class="btn primary"
                          onClick={() => setAppStore("repoModalOpen", true)}
                        >
                          + 添加本地 Git 仓库
                        </button>
                        <button
                          class="btn"
                          onClick={() => setAppStore("settingsModalOpen", true)}
                        >
                          打开设置
                        </button>
                      </div>
                    </div>
                  </div>
                </Show>
              </div>
            </div>

            <AiComposer mode="new" />
          </>
        }
      >
        {(task) => (
          <>
            {/* Clean Thread Header */}
            <div class="canvas-header">
              <div class="canvas-title-wrap">
                <div class="canvas-title">
                  <span class="canvas-title-text">{task().title}</span>
                  <span
                    class={`pill ${task().blocked_kind === "quota" ? "quota" : task().state}`}
                  >
                    {statusLabel(task())}
                  </span>
                </div>
                <div class="canvas-sub">
                  <span>{projectName(task().project_id)}</span>
                  <span>·</span>
                  <span class="mono">{task().branch_name}</span>
                  <span>·</span>
                  <span>{formatMB(task().disk_usage_bytes)}</span>
                </div>
              </div>

              <div class="canvas-actions">
                <Show when={task().state === "failed" && !hasUnresolvedDecision()}>
                  <button
                    class="btn primary sm"
                    onClick={() => void retryFailedTask(task().id)}
                  >
                    {task().session_id || task().stage.includes("重启中断")
                      ? "恢复继续"
                      : "重试"}
                  </button>
                </Show>

                <button
                  type="button"
                  class="btn ghost sm"
                  onClick={() => void openDiffDrawer(task().id, 0)}
                  title="审阅改动 (D)"
                >
                  <span>改动</span>
                  <span class="kbd">D</span>
                </button>

                <Show when={appStore.mode === "live"}>
                  <div class="more-menu-wrap">
                    <button
                      class="btn ghost sm"
                      onClick={() => {
                        setMoreOpen(false);
                        setOpenMenuOpen((v) => !v);
                      }}
                    >
                      打开 ▾
                    </button>
                    <Show when={openMenuOpen()}>
                      <div class="more-menu-popover">
                        <button class="menu-item" onClick={() => void handleOpenExternal(task().id, "cursor")}>
                          Cursor
                        </button>
                        <button class="menu-item" onClick={() => void handleOpenExternal(task().id, "vscode")}>
                          VS Code
                        </button>
                        <button class="menu-item" onClick={() => void handleOpenExternal(task().id, "zed")}>
                          Zed
                        </button>
                        <button class="menu-item" onClick={() => void handleOpenExternal(task().id, "terminal")}>
                          Terminal
                        </button>
                        <button class="menu-item" onClick={() => void handleOpenExternal(task().id, "finder")}>
                          Finder
                        </button>
                      </div>
                    </Show>
                  </div>
                </Show>

                <Show
                  when={
                    appStore.mode === "demo" &&
                    task().state !== "done" &&
                    task().state !== "merged" &&
                    task().state !== "archived"
                  }
                >
                  <button
                    class="btn ghost sm"
                    onClick={() => void simulateAlert("done", task().id)}
                  >
                    模拟完成
                  </button>
                </Show>

                <div class="more-menu-wrap">
                  <button
                    class="btn ghost icon-btn"
                    title="更多"
                    onClick={() => {
                      setOpenMenuOpen(false);
                      setMoreOpen((v) => !v);
                    }}
                  >
                    ⋯
                  </button>
                  <Show when={moreOpen()}>
                    <div class="more-menu-popover">
                      <button
                        class="menu-item"
                        onClick={() => {
                          setMoreOpen(false);
                          void openDiffDrawer(task().id, 0);
                        }}
                      >
                        <span>审阅改动</span>
                        <span class="kbd">D</span>
                      </button>
                      <button
                        class="menu-item"
                        onClick={() => {
                          setMoreOpen(false);
                          void toggleMute(task().id);
                        }}
                      >
                        <span>{task().muted ? "取消静音" : "静音通知"}</span>
                      </button>
                      <Show when={task().state !== "merged" && task().state !== "archived"}>
                        <div class="menu-sep" />
                        <HoldConfirmButton
                          class="menu-hold"
                          label="长按归档线程"
                          holdingLabel="继续按住归档…"
                          onConfirm={() => {
                            setMoreOpen(false);
                            return archiveCurrentTask(task().id);
                          }}
                        />
                      </Show>
                    </div>
                  </Show>
                </div>
              </div>
            </div>

            {/* Clean Agent Transcript */}
            <div class="transcript" ref={transcriptRef}>
              <div class="transcript-inner">
                <Show
                  when={detail()}
                  fallback={
                    <div style={{ color: "var(--text-muted)", "font-size": "12.5px" }}>
                      正在加载对话记录...
                    </div>
                  }
                >
                  <For each={transcriptEvents()}>
                    {(ev, idx) => {
                      if (ev.kind === "message") {
                        const role = String(ev.payload.role ?? "user");
                        const text = String(ev.payload.text ?? "");
                        if (role === "user") {
                          return <div class="turn-user">{text}</div>;
                        }
                        return (
                          <div class="turn-agent">
                            <p class="turn-agent-text">{text}</p>
                            <div class="turn-meta-line">{formatHHMM(ev.timestamp)}</div>
                          </div>
                        );
                      }

                      if (ev.kind === "tool_call_batch") {
                        return (
                          <ToolBatchBar
                            payload={ev.payload as unknown as ToolCallBatchPayload}
                          />
                        );
                      }

                      if (ev.kind === "checkpoint_created") {
                        const cpIdx = () =>
                          transcriptEvents()
                            .slice(0, idx() + 1)
                            .filter((e) => e.kind === "checkpoint_created").length;
                        return (
                          <CheckpointCard
                            taskId={task().id}
                            index={cpIdx()}
                            payload={ev.payload as unknown as CheckpointCreatedPayload}
                          />
                        );
                      }

                      if (ev.kind === "review_comments_sent") {
                        const p = ev.payload as unknown as ReviewCommentsSentPayload;
                        const text = () =>
                          (p.comments ?? [])
                            .map((c) => `${c.path}:${c.line} — ${c.body}`)
                            .join("\n");
                        return (
                          <div class="turn-user">
                            <div style={{ "font-size": "11px", color: "var(--text-muted)", "margin-bottom": "4px" }}>
                              已打包批注发回修改
                            </div>
                            {text()}
                          </div>
                        );
                      }

                      if (ev.kind === "conflict_detected") {
                        const files = () =>
                          ((ev.payload.conflict_files as string[] | undefined) ?? []).join("、");
                        const targetBranch = () => String(ev.payload.target_branch ?? "main");
                        return (
                          <div class="card resolved">
                            <span>
                              合入 <strong>{targetBranch()}</strong> 检测到冲突（{files() || "未知"}），已自动中止合并保持主分支干净。
                            </span>
                            <span style={{ color: "var(--text-muted)" }}>
                              {formatHHMM(ev.timestamp)}
                            </span>
                          </div>
                        );
                      }

                      if (ev.kind === "crash_recovered") {
                        return (
                          <div class="card decision quota">
                            <div class="card-banner">
                              <span class="card-banner-title">
                                <span class="status-dot quota" />
                                <span>应用重启中断</span>
                              </span>
                              <span class="card-banner-time">{formatHHMM(ev.timestamp)}</span>
                            </div>
                            <div class="card-body">
                              <p class="card-summary">
                                {String(ev.payload.reason ?? "上次应用退出导致任务中断，可恢复继续。")}
                              </p>
                              <Show when={task().state === "failed"}>
                                <div class="card-actions">
                                  <button
                                    class="btn primary sm"
                                    onClick={() => void retryFailedTask(task().id)}
                                  >
                                    恢复继续
                                  </button>
                                </div>
                              </Show>
                            </div>
                          </div>
                        );
                      }

                      if (ev.kind === "decision_required" || ev.kind === "error") {
                        const p = ev.payload as unknown as DecisionRequiredPayload;
                        return (
                          <DecisionCard
                            taskId={task().id}
                            timestamp={ev.timestamp}
                            payload={p}
                            resolved={resolvedByCardId().get(p.card_id)}
                          />
                        );
                      }

                      if (ev.kind === "acceptance_ready") {
                        const acc = ev.payload as unknown as AcceptanceReadyPayload;
                        const targetBranch = () =>
                          projectById(task().project_id)?.default_branch ?? "main";
                        const mergeLabel = () => {
                          if (merging()) return "合并中…";
                          if (mergedFlash()) return "已合并 ✓";
                          if (mergeSafety()?.is_direct_checkout) return "标记已合入";
                          if (appStore.mode === "demo") return "模拟合并";
                          return `合并回 ${targetBranch()}`;
                        };
                        const allMergeLabels = [
                          "合并中…",
                          "已合并 ✓",
                          "标记已合入",
                          "模拟合并",
                          `合并回 ${targetBranch()}`,
                        ];
                        return (
                          <div class="turn-agent">
                            <p class="turn-agent-text">{acc.summary}</p>
                            <div class="turn-meta-line">
                              <span
                                style={{
                                  color:
                                    acc.test_status === "passed"
                                      ? "var(--sig-done)"
                                      : acc.test_status === "failed"
                                        ? "var(--sig-blocked)"
                                        : "var(--text-muted)",
                                }}
                              >
                                测试：{acc.test_label ?? acc.test_status}
                              </span>
                              <span>·</span>
                              <span>占盘 {formatMB(acc.disk_usage_bytes)}</span>
                            </div>

                            <Show when={(acc.changed_files ?? []).length > 0}>
                              <div class="chip-row">
                                <For each={acc.changed_files}>
                                  {(f, fIdx) => (
                                    <button
                                      type="button"
                                      class="file-chip"
                                      onClick={() => void openDiffDrawer(task().id, fIdx())}
                                    >
                                      <span>{f.path}</span>
                                      <span class="add-fg">+{f.added}</span>
                                      <span class="del-fg">-{f.deleted}</span>
                                    </button>
                                  )}
                                </For>
                              </div>
                            </Show>

                            <Show when={task().state === "done"}>
                              <div class="card-actions" style={{ "margin-top": "4px" }}>
                                <button
                                  type="button"
                                  class="btn sm"
                                  onClick={() => void openDiffDrawer(task().id, 0)}
                                >
                                  审阅 Diff <span class="kbd">D</span>
                                </button>
                                <TextSwapButton
                                  text={mergeLabel()}
                                  allLabels={allMergeLabels}
                                  class="done sm"
                                  disabled={merging() || !canMerge()}
                                  onClick={() => void handleMerge(task().id)}
                                />
                              </div>
                              <Show when={mergeError()}>
                                <div class="composer-inline-error">{mergeError()}</div>
                              </Show>
                              <Show when={mergeSafety()?.is_direct_checkout}>
                                <div style={{ "font-size": "11.5px", color: "var(--text-muted)" }}>
                                  直连主目录模式：确认后仅标记任务已合入，不删除主仓库。
                                </div>
                              </Show>
                            </Show>
                          </div>
                        );
                      }

                      if (ev.kind === "blob_offloaded") {
                        const blobPath = String(ev.payload.blob_path ?? "");
                        const byteSize = Number(ev.payload.byte_size ?? 0);
                        const loaded = () => loadedBlobs()[ev.event_id];
                        return (
                          <div style={{ display: "flex", "flex-direction": "column", gap: "6px" }}>
                            <div class="chip-row">
                              <button
                                type="button"
                                class="tool-chip"
                                onClick={() => {
                                  if (loaded() === undefined && blobPath) {
                                    void loadOffloadedBlob(ev.event_id, blobPath);
                                  }
                                }}
                              >
                                <span>外置大日志 ({Math.round(byteSize / 1024)} KB)</span>
                                <span style={{ color: "var(--text-muted)" }}>
                                  {loaded() === undefined ? "点击加载" : "已展开"}
                                </span>
                              </button>
                            </div>
                            <Show when={loaded() !== undefined}>
                              <pre class="code-box" style={{ "max-height": "220px", overflow: "auto" }}>
                                {loaded()}
                              </pre>
                            </Show>
                          </div>
                        );
                      }

                      return null;
                    }}
                  </For>

                  {/* Calm Running Indicator (Paseo-style minimal ring + elapsed timer) */}
                  <Show when={isRunning(task())}>
                    <div class="thinking-indicator">
                      <span class="status-ring" aria-hidden="true" />
                      <span>{task().stage || "正在执行…"}</span>
                      <span class="mono" style={{ "font-size": "12px", color: "var(--text-muted)" }}>
                        {elapsedSecs()}s
                      </span>
                    </div>
                  </Show>
                </Show>
              </div>
            </div>

            <Show when={task().state !== "merged" && task().state !== "archived"}>
              <AiComposer mode="thread" task={task()} />
            </Show>
          </>
        )}
      </Show>
    </main>
  );
}

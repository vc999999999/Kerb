import { createEffect, createSignal, For, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import {
  addNewProject,
  appStore,
  bindProjectRepo,
  deleteProjectById,
  effectiveProjectAdapter,
  isProjectLive,
  setActiveProject,
  setAppStore,
} from "../store/appStore";

export function RepoConfigModal() {
  const [newRepoPath, setNewRepoPath] = createSignal("");
  const [editingId, setEditingId] = createSignal<string | null>(null);
  const [editPath, setEditPath] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  const [errorMsg, setErrorMsg] = createSignal<string | null>(null);
  let inputRef: HTMLInputElement | undefined;

  createEffect(() => {
    if (appStore.repoModalOpen) {
      setNewRepoPath("");
      setEditingId(null);
      setEditPath("");
      setErrorMsg(null);
      queueMicrotask(() => inputRef?.focus());
    }
  });

  const firstStatus = () => {
    const first = appStore.projects[0];
    return first ? appStore.runtimeStatuses[first.id] : undefined;
  };

  const handlePickForAdd = async () => {
    try {
      const picked = await kerbApi.pickDirectory();
      if (picked) {
        setNewRepoPath(picked);
        setErrorMsg(null);
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  };

  const handlePickForEdit = async () => {
    try {
      const picked = await kerbApi.pickDirectory();
      if (picked) {
        setEditPath(picked);
        setErrorMsg(null);
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    }
  };

  const handleAdd = async () => {
    const val = newRepoPath().trim();
    if (!val) return;
    setSaving(true);
    setErrorMsg(null);
    try {
      await addNewProject(val);
      setNewRepoPath("");
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleRebind = async (projectId: string) => {
    const val = editPath().trim();
    if (!val) return;
    setSaving(true);
    setErrorMsg(null);
    try {
      await bindProjectRepo(projectId, val);
      setEditingId(null);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleRemove = async (projectId: string) => {
    setSaving(true);
    setErrorMsg(null);
    try {
      await deleteProjectById(projectId);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const inputStyle = {
    flex: 1,
    padding: "7px 10px",
    background: "var(--bg-canvas)",
    border: "1px solid var(--border-strong)",
    color: "var(--text-primary)",
    "font-family": "var(--font-mono)",
    "font-size": "12px",
    outline: "none",
  };

  return (
    <Show when={appStore.repoModalOpen}>
      <div
        class="modal-backdrop"
        onClick={(e) => {
          if (e.target === e.currentTarget) setAppStore("repoModalOpen", false);
        }}
      >
        <div
          class="modal"
          style={{
            "border-color": "var(--border-focus)",
            width: "min(620px, 94vw)",
          }}
        >
          <div class="mono" style={{ "font-weight": "700" }}>
            [PROJECTS // 本地多仓库管理]
          </div>
          <div style={{ "font-size": "12px", color: "var(--text-secondary)" }}>
            同时添加多个本地 Git 仓库并行调度。在顶栏默认 <span class="mono">ALL</span> 视图下跨项目聚合所有阻塞与待验收任务，也可点击单个项目过滤。
          </div>

          <div
            class="code-box"
            style={{
              display: "flex",
              "justify-content": "space-between",
              "flex-wrap": "wrap",
              gap: "8px",
              "font-size": "11px",
            }}
          >
            <div style={{ display: "flex", gap: "12px", "flex-wrap": "wrap" }}>
              <span>
                opencode:{" "}
                <span
                  style={{
                    color: firstStatus()?.opencode_available
                      ? "var(--sig-done)"
                      : "var(--text-muted)",
                  }}
                >
                  {firstStatus()?.opencode_available ? "✓" : "✗"}
                </span>
              </span>
              <span>
                claude:{" "}
                <span
                  style={{
                    color: firstStatus()?.claude_available
                      ? "var(--sig-done)"
                      : "var(--text-muted)",
                  }}
                >
                  {firstStatus()?.claude_available ? "✓" : "✗"}
                </span>
              </span>
              <span>
                codex:{" "}
                <span
                  style={{
                    color: firstStatus()?.codex_available
                      ? "var(--sig-done)"
                      : "var(--text-muted)",
                  }}
                >
                  {firstStatus()?.codex_available ? "✓" : "✗"}
                </span>
              </span>
            </div>
            <span>PROJECTS: {appStore.projects.length}</span>
          </div>

          {/* Add new project */}
          <div style={{ display: "flex", gap: "8px" }}>
            <input
              ref={inputRef}
              type="text"
              value={newRepoPath()}
              onInput={(e) => setNewRepoPath(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.isComposing) {
                  e.preventDefault();
                  void handleAdd();
                }
              }}
              placeholder="输入本地 Git 仓库路径，例如: ~/code/my-project"
              style={inputStyle}
            />
            <button
              class="btn"
              disabled={saving()}
              onClick={() => void handlePickForAdd()}
              title="打开系统原生文件夹选择器"
            >
              浏览…
            </button>
            <button
              class="btn primary"
              disabled={saving() || !newRepoPath().trim()}
              onClick={() => void handleAdd()}
            >
              {saving() ? "校验中..." : "+ 添加项目"}
            </button>
          </div>

          {/* Existing projects */}
          <div class="file-list" style={{ "max-height": "260px", "overflow-y": "auto" }}>
            <For each={appStore.projects}>
              {(proj) => {
                const live = () => isProjectLive(proj.id);
                const adapterTag = () => effectiveProjectAdapter(proj.id).toUpperCase();
                const isEditing = () => editingId() === proj.id;
                return (
                  <div class="project-list-row" style={{ "flex-direction": "column", "align-items": "stretch" }}>
                    <div style={{ display: "flex", "align-items": "center", "justify-content": "space-between", gap: "8px" }}>
                      <div style={{ "min-width": 0 }}>
                        <div style={{ display: "flex", "align-items": "center", gap: "6px" }}>
                          <span style={{ "font-weight": "700" }}>{proj.name}</span>
                          <span style={{ color: "var(--text-muted)" }}>({proj.default_branch})</span>
                          <span class={`pill ${live() ? "done" : "quota"}`}>
                            {live() ? `LIVE · ${adapterTag()}` : "DEMO"}
                          </span>
                        </div>
                        <div
                          style={{
                            "font-size": "11px",
                            color: "var(--text-secondary)",
                            overflow: "hidden",
                            "text-overflow": "ellipsis",
                            "white-space": "nowrap",
                          }}
                        >
                          {proj.repo_path}
                        </div>
                      </div>
                      <div style={{ display: "flex", gap: "6px", "flex-shrink": 0 }}>
                        <button
                          class="btn ghost"
                          onClick={() => {
                            setActiveProject(proj.id);
                            setAppStore("repoModalOpen", false);
                          }}
                        >
                          聚焦
                        </button>
                        <button
                          class="btn ghost"
                          onClick={() => {
                            if (isEditing()) {
                              setEditingId(null);
                            } else {
                              setEditingId(proj.id);
                              setEditPath(proj.repo_path);
                            }
                          }}
                        >
                          {isEditing() ? "收起" : "重绑"}
                        </button>
                        <Show when={appStore.projects.length > 1}>
                          <button
                            class="btn ghost"
                            disabled={saving()}
                            onClick={() => void handleRemove(proj.id)}
                            style={{ color: "var(--sig-blocked)" }}
                          >
                            移除
                          </button>
                        </Show>
                      </div>
                    </div>

                    <Show when={isEditing()}>
                      <div style={{ display: "flex", gap: "6px", "margin-top": "4px" }}>
                        <input
                          type="text"
                          value={editPath()}
                          onInput={(e) => setEditPath(e.currentTarget.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter" && !e.isComposing) {
                              e.preventDefault();
                              void handleRebind(proj.id);
                            }
                          }}
                          style={inputStyle}
                        />
                        <button
                          class="btn"
                          disabled={saving()}
                          onClick={() => void handlePickForEdit()}
                        >
                          浏览…
                        </button>
                        <button
                          class="btn primary"
                          disabled={saving()}
                          onClick={() => void handleRebind(proj.id)}
                        >
                          保存路径
                        </button>
                      </div>
                    </Show>
                  </div>
                );
              }}
            </For>
          </div>

          <Show when={errorMsg()}>
            <div class="mono" style={{ "font-size": "11px", color: "var(--sig-blocked)" }}>
              ERR: {errorMsg()}
            </div>
          </Show>

          <div style={{ display: "flex", "justify-content": "flex-end", gap: "8px" }}>
            <button class="btn" onClick={() => setAppStore("repoModalOpen", false)}>
              完成 <span class="kbd">ESC</span>
            </button>
          </div>
        </div>
      </div>
    </Show>
  );
}

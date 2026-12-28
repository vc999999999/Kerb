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
    return (
      (first ? appStore.runtimeStatuses[first.id] : undefined) ??
      appStore.defaultRuntimeStatus ??
      undefined
    );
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

  return (
    <Show when={appStore.repoModalOpen}>
      <div
        class="modal-backdrop"
        onClick={(e) => {
          if (e.target === e.currentTarget) setAppStore("repoModalOpen", false);
        }}
      >
        <div class="modal" style={{ width: "min(580px, 94vw)" }}>
          <div class="modal-header">
            <h2 class="modal-title">管理本地 Git 仓库</h2>
            <button
              class="btn ghost sm"
              onClick={() => setAppStore("repoModalOpen", false)}
            >
              关闭 <span class="kbd">ESC</span>
            </button>
          </div>

          <div class="cli-status-row">
            <span class="cli-status-item">
              <span class={`proj-dot ${firstStatus()?.opencode_available ? "live" : ""}`} />
              opencode {firstStatus()?.opencode_available ? "就绪" : "未检测到"}
            </span>
            <span class="cli-status-item">
              <span class={`proj-dot ${firstStatus()?.claude_available ? "live" : ""}`} />
              claude {firstStatus()?.claude_available ? "就绪" : "未检测到"}
            </span>
            <span class="cli-status-item">
              <span class={`proj-dot ${firstStatus()?.codex_available ? "live" : ""}`} />
              codex {firstStatus()?.codex_available ? "就绪" : "未检测到"}
            </span>
          </div>

          <div style={{ display: "flex", gap: "8px" }}>
            <input
              ref={inputRef}
              class="field-input mono"
              type="text"
              value={newRepoPath()}
              onInput={(e) => setNewRepoPath(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.isComposing) {
                  e.preventDefault();
                  void handleAdd();
                }
              }}
              placeholder="输入本地 Git 仓库路径，例如 ~/code/my-project"
            />
            <button class="btn" disabled={saving()} onClick={() => void handlePickForAdd()}>
              浏览…
            </button>
            <button
              class="btn primary"
              disabled={saving() || !newRepoPath().trim()}
              onClick={() => void handleAdd()}
            >
              {saving() ? "校验中..." : "添加"}
            </button>
          </div>

          <Show when={appStore.projects.length > 0}>
            <div class="file-list" style={{ "max-height": "260px", "overflow-y": "auto" }}>
              <For each={appStore.projects}>
                {(proj) => {
                  const live = () => isProjectLive(proj.id);
                  const adapterTag = () => effectiveProjectAdapter(proj.id);
                  const isEditing = () => editingId() === proj.id;
                  return (
                    <div class="project-list-row">
                      <div style={{ display: "flex", "align-items": "center", "justify-content": "space-between", gap: "8px" }}>
                        <div style={{ "min-width": 0 }}>
                          <div style={{ display: "flex", "align-items": "center", gap: "6px" }}>
                            <span style={{ "font-weight": "600" }}>{proj.name}</span>
                            <span style={{ color: "var(--text-muted)" }}>{proj.default_branch}</span>
                            <span class={`pill ${live() ? "done" : "quota"}`}>
                              {live() ? `就绪 · ${adapterTag()}` : "未就绪"}
                            </span>
                          </div>
                          <div
                            class="mono"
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
                        <div style={{ display: "flex", gap: "4px", "flex-shrink": 0 }}>
                          <button
                            class="btn ghost sm"
                            onClick={() => {
                              setActiveProject(proj.id);
                              setAppStore("repoModalOpen", false);
                            }}
                          >
                            聚焦
                          </button>
                          <button
                            class="btn ghost sm"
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
                              class="btn ghost sm"
                              disabled={saving()}
                              style={{ color: "var(--sig-blocked)" }}
                              onClick={() => void handleRemove(proj.id)}
                            >
                              移除
                            </button>
                          </Show>
                        </div>
                      </div>

                      <Show when={isEditing()}>
                        <div style={{ display: "flex", gap: "6px" }}>
                          <input
                            class="field-input mono"
                            type="text"
                            value={editPath()}
                            onInput={(e) => setEditPath(e.currentTarget.value)}
                            onKeyDown={(e) => {
                              if (e.key === "Enter" && !e.isComposing) {
                                e.preventDefault();
                                void handleRebind(proj.id);
                              }
                            }}
                          />
                          <button class="btn sm" disabled={saving()} onClick={() => void handlePickForEdit()}>
                            浏览…
                          </button>
                          <button class="btn primary sm" disabled={saving()} onClick={() => void handleRebind(proj.id)}>
                            保存
                          </button>
                        </div>
                      </Show>
                    </div>
                  );
                }}
              </For>
            </div>
          </Show>

          <Show when={errorMsg()}>
            <div class="inline-error-box" role="alert">
              {errorMsg()}
            </div>
          </Show>

          <div class="modal-footer">
            <button class="btn" onClick={() => setAppStore("repoModalOpen", false)}>
              完成
            </button>
          </div>
        </div>
      </div>
    </Show>
  );
}

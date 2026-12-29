import { createEffect, createSignal, For, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import {
  addNewProject,
  appStore,
  bindProjectRepo,
  deleteProjectById,
  effectiveProjectAdapter,
  isProjectLive,
  projectTaskCounts,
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

  const addPath = async (rawPath: string) => {
    const val = rawPath.trim();
    if (!val) return;
    const wasEmpty = appStore.projects.length === 0;
    setSaving(true);
    setErrorMsg(null);
    try {
      const created = await addNewProject(val);
      setNewRepoPath("");
      if (wasEmpty) {
        setActiveProject(created.id);
        setAppStore("repoModalOpen", false);
      }
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handlePickAndAdd = async () => {
    try {
      const picked = await kerbApi.pickDirectory();
      if (picked) {
        await addPath(picked);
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
        <div class="modal" style={{ width: "min(600px, 94vw)" }}>
          <div class="modal-header">
            <h2 class="modal-title">Workspaces</h2>
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => setAppStore("repoModalOpen", false)}
            >
              Close <span class="kbd">ESC</span>
            </button>
          </div>

          <div style={{ "font-size": "12.5px", color: "var(--text-muted)" }}>
            Select a folder to filter tasks. Git repos automatically isolate changes in worktrees.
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
                  void addPath(newRepoPath());
                }
              }}
              placeholder="Local folder or Git repo path, e.g. ~/code/app"
            />
            <button
              type="button"
              class="btn"
              disabled={saving()}
              onClick={() => void handlePickAndAdd()}
            >
              Browse &amp; Add…
            </button>
            <button
              type="button"
              class="btn primary"
              disabled={saving() || !newRepoPath().trim()}
              onClick={() => void addPath(newRepoPath())}
            >
              {saving() ? "Adding…" : "Add"}
            </button>
          </div>

          <Show when={appStore.projects.length > 0}>
            <div class="file-list" style={{ "max-height": "300px", "overflow-y": "auto" }}>
              <For each={appStore.projects}>
                {(proj) => {
                  const live = () => isProjectLive(proj.id);
                  const adapterTag = () => effectiveProjectAdapter(proj.id);
                  const isEditing = () => editingId() === proj.id;
                  const isCurrent = () =>
                    appStore.projects.length === 1 || appStore.activeProjectId === proj.id;
                  const counts = () => projectTaskCounts(proj.id);
                  const hasAnyCount = () =>
                    counts().decision > 0 || counts().ready > 0 || counts().running > 0;
                  return (
                    <div class={`project-list-row workspace-row ${isCurrent() ? "current" : ""}`}>
                      <div class="workspace-row-main">
                        <button
                          type="button"
                          class="workspace-row-select"
                          onClick={() => {
                            setActiveProject(proj.id);
                            setAppStore("repoModalOpen", false);
                          }}
                        >
                          <div class="workspace-row-title">
                            <span class={`proj-dot ${live() ? "live" : ""}`} />
                            <span class="workspace-name">{proj.name}</span>
                            <span class="workspace-branch mono">{proj.default_branch}</span>
                            <span class={`pill ${live() ? "done" : "quota"}`}>
                              {live() ? `Ready · ${adapterTag()}` : "Not Ready"}
                            </span>
                            <Show when={isCurrent()}>
                              <span class="workspace-current-badge">Active</span>
                            </Show>
                          </div>
                          <div class="workspace-row-sub">
                            <span class="mono workspace-path">{proj.repo_path}</span>
                            <Show when={hasAnyCount()}>
                              <span class="ambient-ws-counts mono">
                                <Show when={counts().decision > 0}>
                                  <span class="ws-count-dot decision">{counts().decision}</span>
                                </Show>
                                <Show when={counts().ready > 0}>
                                  <span class="ws-count-dot ready">{counts().ready}</span>
                                </Show>
                                <Show when={counts().running > 0}>
                                  <span class="ws-count-dot running">{counts().running}</span>
                                </Show>
                              </span>
                            </Show>
                          </div>
                        </button>

                        <div class="workspace-row-actions">
                          <button
                            type="button"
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
                            {isEditing() ? "Hide" : "Change Path"}
                          </button>
                          <Show when={appStore.projects.length > 1}>
                            <button
                              type="button"
                              class="btn ghost sm"
                              disabled={saving()}
                              style={{ color: "var(--sig-blocked)" }}
                              onClick={() => void handleRemove(proj.id)}
                            >
                              Remove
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
                          <button
                            type="button"
                            class="btn sm"
                            disabled={saving()}
                            onClick={() => void handlePickForEdit()}
                          >
                            Browse…
                          </button>
                          <button
                            type="button"
                            class="btn primary sm"
                            disabled={saving()}
                            onClick={() => void handleRebind(proj.id)}
                          >
                            Save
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
            <button
              type="button"
              class="btn"
              onClick={() => setAppStore("repoModalOpen", false)}
            >
              Done
            </button>
          </div>
        </div>
      </div>
    </Show>
  );
}

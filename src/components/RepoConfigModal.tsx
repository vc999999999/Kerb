import { errorMessage } from "../utils/errors";
import { createEffect, createSignal, For, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import { openHarnessDnaModal } from "../api/harness";
import { t } from "../i18n";
import { ModalShell } from "./ui/ModalShell";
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
  // Workspace whose "Remove" was clicked once and is waiting for a confirming second click.
  const [confirmRemoveId, setConfirmRemoveId] = createSignal<string | null>(null);
  let inputRef: HTMLInputElement | undefined;

  createEffect(() => {
    if (appStore.repoModalOpen) {
      setNewRepoPath("");
      setEditingId(null);
      setEditPath("");
      setErrorMsg(null);
      setConfirmRemoveId(null);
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
      setErrorMsg(errorMessage(err));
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
      setErrorMsg(errorMessage(err));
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
      setErrorMsg(errorMessage(err));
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
      setErrorMsg(errorMessage(err));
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
      setErrorMsg(errorMessage(err));
    } finally {
      setSaving(false);
      setConfirmRemoveId(null);
    }
  };

  // Removing a workspace deletes every task and event in it, so it takes two clicks:
  // the first arms the button, the second (within the same row) goes through.
  const onRemoveClick = (projectId: string) => {
    if (confirmRemoveId() === projectId) {
      void handleRemove(projectId);
    } else {
      setConfirmRemoveId(projectId);
    }
  };

  return (
    <ModalShell
      open={appStore.repoModalOpen}
      onClose={() => setAppStore("repoModalOpen", false)}
      width="min(600px, 94vw)"
      title={t("Workspaces", "工作区")}
    >

          <div style={{ "font-size": "12.5px", color: "var(--text-muted)" }}>
            {t(
              "Select a folder to filter tasks. Git repos automatically isolate changes in worktrees.",
              "选择目录以筛选任务，Git 仓库会自动通过 Worktree 隔离改动。",
            )}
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
              placeholder={t("Local folder or Git repo path, e.g. ~/code/app", "本地目录或 Git 仓库路径，例如 ~/code/app")}
            />
            <button
              type="button"
              class="btn"
              disabled={saving()}
              onClick={() => void handlePickAndAdd()}
            >
              {t("Browse & Add…", "浏览并添加…")}
            </button>
            <button
              type="button"
              class="btn primary"
              disabled={saving() || !newRepoPath().trim()}
              onClick={() => void addPath(newRepoPath())}
            >
              {saving() ? t("Adding…", "添加中…") : t("Add", "添加")}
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
                              {live() ? `${t("Ready", "就绪")} · ${adapterTag()}` : t("Not Ready", "未就绪")}
                            </span>
                            <Show when={isCurrent()}>
                              <span class="workspace-current-badge">{t("Active", "当前")}</span>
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
                              setAppStore("repoModalOpen", false);
                              openHarnessDnaModal(proj.id);
                            }}
                          >
                            {t("DNA", "DNA")}
                          </button>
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
                            {isEditing() ? t("Hide", "收起") : t("Change Path", "修改路径")}
                          </button>
                          <Show when={appStore.projects.length > 1}>
                            <button
                              type="button"
                              class={`btn ghost sm ${confirmRemoveId() === proj.id ? "danger" : ""}`}
                              disabled={saving()}
                              title={
                                confirmRemoveId() === proj.id
                                  ? t("Click again to remove this workspace and all its tasks", "再次点击以移除该工作区及其全部任务")
                                  : t("Remove", "移除")
                              }
                              onClick={() => onRemoveClick(proj.id)}
                            >
                              {confirmRemoveId() === proj.id ? t("Confirm Remove", "确认移除") : t("Remove", "移除")}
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
                            {t("Browse…", "浏览…")}
                          </button>
                          <button
                            type="button"
                            class="btn primary sm"
                            disabled={saving()}
                            onClick={() => void handleRebind(proj.id)}
                          >
                            {t("Save", "保存")}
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
              {t("Done", "完成")}
            </button>
          </div>
    </ModalShell>
  );
}

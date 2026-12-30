import type { AdapterKind, ExtendedRuntimeStatus } from "../types/extensions";
import { produce } from "solid-js/store";
import { kerbApi } from "../api/kerb";
import { appStore, setAppStore } from "./state";
import type { GlobalSettings, Project } from "../types/protocol";

export function projectById(projectId: string | null | undefined): Project | undefined {
  if (!projectId) return undefined;
  return appStore.projects.find((p) => p.id === projectId);
}

export function projectName(projectId: string | null | undefined): string {
  return projectById(projectId)?.name ?? "project";
}

export function activeProject(): Project | null {
  if (appStore.activeProjectId === "all") return null;
  return projectById(appStore.activeProjectId) ?? null;
}

export function effectiveDispatchProject(): Project | null {
  const focused = activeProject();
  if (focused) return focused;
  const preferred = projectById(appStore.dispatchProjectId);
  if (preferred) return preferred;
  return appStore.projects[0] ?? null;
}

export function effectiveProjectAdapter(projectId: string): AdapterKind {
  const proj = projectById(projectId);
  const raw = (
    proj?.adapter_override?.trim() ||
    appStore.globalSettings?.default_adapter ||
    "opencode"
  ).toLowerCase();
  if (raw === "claude_code" || raw === "claude") return "claude_code";
  if (raw === "codex" || raw === "cursor" || raw === "pi") return raw;
  return "opencode";
}

export function isProjectLive(projectId: string): boolean {
  if (appStore.mode !== "live") return false;
  const st = appStore.runtimeStatuses[projectId] as ExtendedRuntimeStatus | undefined;
  if (!st?.repo_valid) return false;
  const adapter = effectiveProjectAdapter(projectId);
  if (adapter === "claude_code") return Boolean(st.claude_available);
  if (adapter === "codex") return Boolean(st.codex_available);
  if (adapter === "cursor") return Boolean(st.cursor_available);
  if (adapter === "pi") return Boolean(st.pi_available);
  return Boolean(st.opencode_available);
}

export function setActiveProject(projectId: string): void {
  setAppStore("activeProjectId", projectId);
  if (projectId !== "all") {
    setAppStore("dispatchProjectId", projectId);
  }
}

export async function refreshAllRuntimeStatuses(): Promise<void> {
  if (appStore.mode !== "live") return;
  try {
    const [map, fallback] = await Promise.all([
      kerbApi.getAllRuntimeStatuses(),
      kerbApi.getRuntimeStatus(),
    ]);
    setAppStore({
      runtimeStatuses: map,
      defaultRuntimeStatus: fallback,
    });
  } catch {
    // ignore runtime probe failures
  }
}

export async function saveProjectAndGlobalSettings(
  projectId: string | null,
  instructions: string,
  settings: GlobalSettings,
): Promise<void> {
  const updatedProj = projectId
    ? await kerbApi.updateCoordinatorInstructions(projectId, instructions)
    : null;
  const res = await kerbApi.updateGlobalSettings(settings);
  setAppStore(
    produce((draft) => {
      if (updatedProj) {
        const idx = draft.projects.findIndex((p) => p.id === updatedProj.id);
        if (idx !== -1) draft.projects[idx] = updatedProj;
      }
      draft.globalSettings = res.global_settings;
      draft.defaultRuntimeStatus = res.runtime_status;
      draft.settingsModalOpen = false;
    }),
  );
  await refreshAllRuntimeStatuses();
}

export async function saveProjectAdapterOverride(
  projectId: string,
  adapterOverride: string | null,
): Promise<void> {
  const updated = await kerbApi.updateProjectAdapter(projectId, adapterOverride);
  setAppStore(
    produce((draft) => {
      const idx = draft.projects.findIndex((p) => p.id === updated.id);
      if (idx !== -1) draft.projects[idx] = updated;
    }),
  );
}

export async function addNewProject(repoPath: string): Promise<Project> {
  const res = await kerbApi.addProject(repoPath);
  setAppStore(
    produce((draft) => {
      draft.projects.push(res.project);
      draft.runtimeStatuses[res.project.id] = res.runtime_status;
      draft.dispatchProjectId = res.project.id;
    }),
  );
  return res.project;
}

export async function quickInitWorkspace(): Promise<Project> {
  const res = await kerbApi.quickInitWorkspace();
  setAppStore(
    produce((draft) => {
      const idx = draft.projects.findIndex((p) => p.id === res.project.id);
      if (idx === -1) {
        draft.projects.push(res.project);
      } else {
        draft.projects[idx] = res.project;
      }
      draft.globalSettings = res.global_settings;
      draft.defaultRuntimeStatus = res.runtime_status;
      draft.runtimeStatuses[res.project.id] = res.runtime_status;
      draft.activeProjectId = res.project.id;
      draft.dispatchProjectId = res.project.id;
    }),
  );
  await refreshAllRuntimeStatuses();
  return res.project;
}

export async function bindProjectRepo(projectId: string, repoPath: string): Promise<void> {
  const res = await kerbApi.setProjectRepo(projectId, repoPath);
  setAppStore(
    produce((draft) => {
      const idx = draft.projects.findIndex((p) => p.id === res.project.id);
      if (idx !== -1) {
        draft.projects[idx] = res.project;
      }
      draft.runtimeStatuses[res.project.id] = res.runtime_status;
    }),
  );
}

export async function deleteProjectById(projectId: string): Promise<void> {
  await kerbApi.removeProject(projectId);
  setAppStore(
    produce((draft) => {
      draft.projects = draft.projects.filter((p) => p.id !== projectId);
      delete draft.runtimeStatuses[projectId];
      const removedTaskIds = new Set(
        draft.tasks.filter((t) => t.project_id === projectId).map((t) => t.id),
      );
      draft.tasks = draft.tasks.filter((t) => t.project_id !== projectId);
      draft.coordinatorEvents = draft.coordinatorEvents.filter((e) => e.project_id !== projectId);
      for (const tid of removedTaskIds) {
        delete draft.taskDetails[tid];
      }
      if (draft.activeProjectId === projectId) {
        draft.activeProjectId = "all";
      }
      if (draft.dispatchProjectId === projectId) {
        draft.dispatchProjectId = draft.projects[0]?.id ?? null;
      }
    }),
  );
}

export function openSettings(tab: "general" | "memory" = "general"): void {
  setAppStore({ settingsInitialTab: tab, settingsModalOpen: true });
}

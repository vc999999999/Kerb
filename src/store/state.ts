import { createStore } from "solid-js/store";
import type {
  DiffFileSnapshot,
  GlobalSettings,
  HarnessEvent,
  PlanPreviewPayload,
  PlanTaskItem,
  Project,
  RuntimeStatus,
  Task,
  TaskDetail,
  ToastAlert,
} from "../types/protocol";

interface ToastItem extends ToastAlert {
  paused: boolean;
}

interface PlanDraftState {
  items: PlanTaskItem[];
  selectedIds: string[];
  editing: boolean;
}

interface AppStoreState {
  mode: "live" | "demo";
  actionError: string | null;
  loading: boolean;
  error: string | null;
  theme: "carbon" | "paper";
  projects: Project[];
  activeProjectId: string; // "all" or project.id
  dispatchProjectId: string | null;
  globalSettings: GlobalSettings | null;
  defaultRuntimeStatus: RuntimeStatus | null;
  runtimeStatuses: Record<string, RuntimeStatus>;
  tasks: Task[];
  coordinatorEvents: HarnessEvent[];
  taskDetails: Record<string, TaskDetail>;
  quickDispatchOpen: boolean;
  checkpointModalTaskId: string | null;
  discardConfirmTaskId: string | null;
  ambientPopover: null | "repo" | "demo" | "policy";
  expandedCardId: string | null;
  planDraft: PlanDraftState | null;
  homeTemplate: string | null;
  homePlanMode: boolean;
  activePlanSession: {
    projectId: string;
    plan: PlanPreviewPayload;
  } | null;
  queuedFollowUps: Record<string, string>;
  repoModalOpen: boolean;
  settingsModalOpen: boolean;
  autopilotsModalOpen: boolean;
  dnaModalProjectId: string | null;
  dnaRevision: number;
  drawerTaskId: string | null;
  drawerFileIdx: number;
  drawerLiveFiles: DiffFileSnapshot[] | null;
  drawerCheckpoint: { id: string; label: string; files: DiffFileSnapshot[] } | null;
  draftCommentLine: number | null;
  toasts: ToastItem[];
}

export const [appStore, setAppStore] = createStore<AppStoreState>({
  loading: true,
  mode: "live",
  actionError: null,
  error: null,
  theme: "carbon",
  projects: [],
  activeProjectId: "all",
  dispatchProjectId: null,
  globalSettings: null,
  defaultRuntimeStatus: null,
  runtimeStatuses: {},
  tasks: [],
  coordinatorEvents: [],
  taskDetails: {},
  quickDispatchOpen: false,
  checkpointModalTaskId: null,
  discardConfirmTaskId: null,
  ambientPopover: null,
  expandedCardId: null,
  planDraft: null,
  homeTemplate: null,
  homePlanMode: false,
  activePlanSession: null,
  queuedFollowUps: {},
  repoModalOpen: false,
  settingsModalOpen: false,
  autopilotsModalOpen: false,
  dnaModalProjectId: null,
  dnaRevision: 0,
  drawerTaskId: null,
  drawerFileIdx: 0,
  drawerLiveFiles: null,
  drawerCheckpoint: null,
  draftCommentLine: null,
  toasts: [],
});

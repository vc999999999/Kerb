import { invoke } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";
import { setAppStore } from "../store/state";
import type {
  AdapterKind,
  CoordinatorReply,
  HarnessDnaSnapshot,
  HarnessProposal,
  HarnessRule,
  HarnessRuleCreateInput,
  ProbeResult,
} from "../types/protocol";

export function openHarnessDnaModal(projectId: string): void {
  setAppStore("dnaModalProjectId", projectId);
}

export function emitHarnessDnaChanged(): void {
  setAppStore("dnaRevision", (n) => n + 1);
}

export function classifyPromptScope(prompt: string): "rust" | "frontend" | "tests" | "docs" | "general" {
  const low = prompt.toLowerCase();
  if (/(cargo|rust|tauri|src-tauri|\.rs)/.test(low)) return "rust";
  if (/(css|tsx|ui|component|frontend|前端|界面|样式)/.test(low)) return "frontend";
  if (/(test|pytest|playwright|测试)/.test(low)) return "tests";
  if (/(readme|docs|\.md|文档)/.test(low)) return "docs";
  return "general";
}

export const harnessApi = {
  getDna: (projectId: string) => invoke<HarnessDnaSnapshot>("get_harness_dna", { projectId }),
  listProposals: (projectId?: string | null) =>
    invoke<HarnessProposal[]>("list_harness_proposals", {
      projectId: projectId && projectId !== "all" ? projectId : null,
    }),
  createRule: (input: HarnessRuleCreateInput) => invoke<HarnessRule>("create_harness_rule", { input }),
  toggleRule: (ruleId: string, enabled: boolean) =>
    invoke<HarnessRule>("toggle_harness_rule", { ruleId, enabled }),
  deleteRule: (ruleId: string) => invoke<void>("delete_harness_rule", { ruleId }),
  resolveProposal: (proposalId: string, adopt: boolean) =>
    invoke<HarnessProposal>("resolve_harness_proposal", { proposalId, adopt }),
  probeProposal: (proposalId: string) =>
    invoke<HarnessProposal>("probe_harness_proposal", { proposalId }),
  probeVerifyGate: (projectId: string, command: string) =>
    invoke<ProbeResult>("probe_verify_gate_command", { projectId, command }),
  exportDna: (projectId: string) => invoke<string>("export_harness_dna", { projectId }),
  dispatchSquad: (projectId: string, message: string, squadAdapters?: string[]) =>
    invoke<CoordinatorReply>("send_coordinator_message", {
      projectId,
      message,
      squadAdapters: squadAdapters && squadAdapters.length > 0 ? squadAdapters : null,
    }),
};

const SQUAD_POOL_PREFIX = "kerb_squad_pool_v1:";
const ENABLED_ADAPTERS_KEY = "kerb_enabled_adapters_v1";
const KNOWN_ADAPTERS: AdapterKind[] = ["codex", "opencode", "claude_code", "cursor", "pi"];

function readEnabledAdapters(): AdapterKind[] | null {
  try {
    const raw = window.localStorage.getItem(ENABLED_ADAPTERS_KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return null;
    const clean = parsed.filter((x): x is AdapterKind => KNOWN_ADAPTERS.includes(x as AdapterKind));
    return clean.length > 0 ? clean : null;
  } catch {
    return null;
  }
}

const [enabledAdaptersSignal, setEnabledAdaptersSignal] = createSignal<AdapterKind[] | null>(
  typeof window !== "undefined" ? readEnabledAdapters() : null,
);

export function isAdapterEnabled(kind: AdapterKind): boolean {
  const list = enabledAdaptersSignal();
  return list === null || list.includes(kind);
}

export function toggleAdapterEnabled(kind: AdapterKind, availablePool: AdapterKind[]): void {
  const base = enabledAdaptersSignal() ?? availablePool;
  const activeInPool = base.filter((k) => availablePool.includes(k));
  const next = activeInPool.includes(kind)
    ? activeInPool.length <= 1
      ? activeInPool
      : activeInPool.filter((k) => k !== kind)
    : [...activeInPool, kind];
  if (next === activeInPool) return;
  setEnabledAdaptersSignal(next);
  try {
    window.localStorage.setItem(ENABLED_ADAPTERS_KEY, JSON.stringify(next));
  } catch {
    // Ignore quota errors
  }
  emitHarnessDnaChanged();
}

export function loadSquadPool(projectId: string): AdapterKind[] {
  try {
    const raw = window.localStorage.getItem(`${SQUAD_POOL_PREFIX}${projectId}`);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((x): x is AdapterKind => KNOWN_ADAPTERS.includes(x as AdapterKind));
  } catch {
    return [];
  }
}

export function saveSquadPool(projectId: string, pool: AdapterKind[]): void {
  try {
    window.localStorage.setItem(`${SQUAD_POOL_PREFIX}${projectId}`, JSON.stringify(pool));
  } catch {
    // Ignore quota errors
  }
}

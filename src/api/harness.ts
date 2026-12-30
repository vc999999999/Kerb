import { invoke } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";
import { t } from "../i18n";
import type {
  AdapterKind,
  HarnessDnaSnapshot,
  HarnessProposal,
  HarnessRule,
  HarnessRuleCreateInput,
  HarnessRuleKind,
  ProbeResult,
} from "../types/extensions";
import type { CoordinatorReply } from "../types/protocol";

const OPEN_EVENT = "kerb:open-dna";
const CHANGED_EVENT = "kerb:dna-changed";

export function openHarnessDnaModal(projectId: string): void {
  window.dispatchEvent(new CustomEvent(OPEN_EVENT, { detail: { projectId } }));
}

export function onOpenHarnessDna(handler: (projectId: string) => void): () => void {
  const listener = (e: Event) => {
    const pid = (e as CustomEvent<{ projectId?: string }>).detail?.projectId;
    if (pid) handler(pid);
  };
  window.addEventListener(OPEN_EVENT, listener);
  return () => window.removeEventListener(OPEN_EVENT, listener);
}

export function emitHarnessDnaChanged(): void {
  window.dispatchEvent(new CustomEvent(CHANGED_EVENT));
}

export function onHarnessDnaChanged(handler: () => void): () => void {
  window.addEventListener(CHANGED_EVENT, handler);
  return () => window.removeEventListener(CHANGED_EVENT, handler);
}

export type HarnessScope = "rust" | "frontend" | "tests" | "docs" | "general";

export function classifyPromptScope(prompt: string): HarnessScope {
  const low = prompt.toLowerCase();
  if (/(cargo|rust|tauri|src-tauri|\.rs)/.test(low)) return "rust";
  if (/(css|tsx|ui|component|frontend|前端|界面|样式)/.test(low)) return "frontend";
  if (/(test|pytest|playwright|测试)/.test(low)) return "tests";
  if (/(readme|docs|\.md|文档)/.test(low)) return "docs";
  return "general";
}

export function dnaKindLabel(kind: HarnessRuleKind): string {
  switch (kind) {
    case "guard_allow":
      return t("ALLOW", "放行");
    case "guard_deny":
      return t("DENY", "拦截");
    case "verify_gate":
      return t("GATE", "门禁");
    case "pitfall":
      return t("PITFALL", "避坑");
    case "route_pref":
      return t("ROUTE", "路由");
    default:
      return kind;
  }
}

export const harnessApi = {
  getDna: (projectId: string): Promise<HarnessDnaSnapshot> =>
    invoke<HarnessDnaSnapshot>("get_harness_dna", { projectId }),

  listProposals: (projectId?: string | null): Promise<HarnessProposal[]> =>
    invoke<HarnessProposal[]>("list_harness_proposals", {
      projectId: projectId && projectId !== "all" ? projectId : null,
    }),

  createRule: (input: HarnessRuleCreateInput): Promise<HarnessRule> =>
    invoke<HarnessRule>("create_harness_rule", { input }),

  toggleRule: (ruleId: string, enabled: boolean): Promise<HarnessRule> =>
    invoke<HarnessRule>("toggle_harness_rule", { ruleId, enabled }),

  deleteRule: (ruleId: string): Promise<void> =>
    invoke<void>("delete_harness_rule", { ruleId }),

  resolveProposal: (proposalId: string, adopt: boolean): Promise<HarnessProposal> =>
    invoke<HarnessProposal>("resolve_harness_proposal", { proposalId, adopt }),

  probeProposal: (proposalId: string): Promise<HarnessProposal> =>
    invoke<HarnessProposal>("probe_harness_proposal", { proposalId }),

  probeVerifyGate: (projectId: string, command: string): Promise<ProbeResult> =>
    invoke<ProbeResult>("probe_verify_gate_command", { projectId, command }),

  exportDna: (projectId: string): Promise<string> =>
    invoke<string>("export_harness_dna", { projectId }),

  dispatchSquad: (
    projectId: string,
    message: string,
    squadAdapters?: string[],
  ): Promise<CoordinatorReply> =>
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

export function enabledAdapters(): AdapterKind[] | null {
  return enabledAdaptersSignal();
}

export function isAdapterEnabled(kind: AdapterKind): boolean {
  const list = enabledAdaptersSignal();
  return list === null || list.includes(kind);
}

export function toggleAdapterEnabled(kind: AdapterKind, availablePool: AdapterKind[]): void {
  const base = enabledAdaptersSignal() ?? availablePool;
  const activeInPool = base.filter((k) => availablePool.includes(k));
  let next: AdapterKind[];
  if (activeInPool.includes(kind)) {
    if (activeInPool.length <= 1) return; // Always keep at least 1 local agent enabled
    next = activeInPool.filter((k) => k !== kind);
  } else {
    next = [...activeInPool, kind];
  }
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

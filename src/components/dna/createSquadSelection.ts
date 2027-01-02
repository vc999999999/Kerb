import { createEffect, createSignal, onCleanup, type Accessor } from "solid-js";
import {
  classifyPromptScope,
  harnessApi,
  loadSquadPool,
  saveSquadPool,
} from "../../api/harness";
import { appStore } from "../../store/appStore";
import type { AdapterKind, HarnessRule } from "../../types/protocol";
import { availableAdaptersForProject, supportsSquad } from "./SquadAgentPicker";

export function createSquadSelection(
  projectId: Accessor<string | undefined>,
  enabled: Accessor<boolean> = () => true,
) {
  const [pool, setPool] = createSignal<AdapterKind[]>([]);
  const [routeRules, setRouteRules] = createSignal<HarnessRule[]>([]);

  let selectedProject: string | undefined;
  createEffect(() => {
    const id = projectId();
    if (!enabled() || !id) {
      selectedProject = undefined;
      setPool([]);
      return;
    }
    const available = availableAdaptersForProject(id);
    const selectionChanged = selectedProject !== id;
    selectedProject = id;
    setPool((current) => {
      const selected = selectionChanged ? loadSquadPool(id) : current;
      const kept = selected.filter((adapter) => available.includes(adapter));
      if (kept.length > 1 && !kept.every(supportsSquad)) return [kept[0]];
      return kept.length ? kept : [available[0]];
    });
  });

  createEffect(() => {
    const id = projectId();
    void appStore.dnaRevision;
    setRouteRules([]);
    if (!enabled() || !id) return;

    let active = true;
    void harnessApi
      .getDna(id)
      .then(({ rules }) => {
        if (active) {
          setRouteRules(rules.filter((rule) => rule.kind === "route_pref" && rule.enabled));
        }
      })
      .catch(() => {
        if (active) setRouteRules([]);
      });
    onCleanup(() => {
      active = false;
    });
  });

  function handlePoolChange(next: AdapterKind[]) {
    setPool(next);
    const id = projectId();
    if (id) saveSquadPool(id, next);
  }

  function preferredAdapter(prompt: string): string | null {
    const rules = routeRules();
    if (!rules.length) return null;
    const scope = classifyPromptScope(prompt);
    return (
      rules.find((rule) => rule.pattern === scope)?.value ??
      rules.find((rule) => rule.pattern === "general")?.value ??
      null
    );
  }

  return { pool, handlePoolChange, preferredAdapter };
}

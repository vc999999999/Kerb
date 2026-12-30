import { createEffect, createSignal, onCleanup, type Accessor } from "solid-js";
import {
  classifyPromptScope,
  harnessApi,
  loadSquadPool,
  onHarnessDnaChanged,
  saveSquadPool,
} from "../../api/harness";
import type { AdapterKind, HarnessRule } from "../../types/extensions";
import { availableAdaptersForProject } from "./SquadAgentPicker";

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
      return kept.length ? kept : [available[0]];
    });
  });

  createEffect(() => {
    const id = projectId();
    setRouteRules([]);
    if (!enabled() || !id) return;

    let active = true;
    let revision = 0;
    const refresh = () => {
      const current = ++revision;
      void harnessApi
        .getDna(id)
        .then(({ rules }) => {
          if (active && current === revision) {
            setRouteRules(rules.filter((rule) => rule.kind === "route_pref" && rule.enabled));
          }
        })
        .catch(() => {
          if (active && current === revision) setRouteRules([]);
        });
    };
    refresh();
    const unsubscribe = onHarnessDnaChanged(refresh);
    onCleanup(() => {
      active = false;
      unsubscribe();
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

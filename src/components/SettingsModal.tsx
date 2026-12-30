import { createEffect, createSignal, For, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import type { AdapterKind, ExtendedRuntimeStatus } from "../types/extensions";
import { AgentIcon } from "./ui/AgentIcon";
import {
  appStore,
  effectiveDispatchProject,
  projectById,
  refreshAllRuntimeStatuses,
  saveProjectAdapterOverride,
  saveProjectAndGlobalSettings,
  setAppStore,
  toggleTheme,
} from "../store/appStore";

export function SettingsModal() {
  const [selectedProjectId, setSelectedProjectId] = createSignal("");
  const [instructions, setInstructions] = createSignal("");
  const [adapterOverride, setAdapterOverride] = createSignal("");
  const [defaultAdapter, setDefaultAdapter] = createSignal<AdapterKind>("opencode");
  const [permissionPolicy, setPermissionPolicy] = createSignal<"guardrail" | "strict" | "bypass">("guardrail");
  const [workspaceMode, setWorkspaceMode] = createSignal<"worktree" | "direct">("worktree");
  const [diskLimitMb, setDiskLimitMb] = createSignal(1024);
  const [timeoutSecs, setTimeoutSecs] = createSignal(600);
  const [maxErrors, setMaxErrors] = createSignal(3);
  const [macosSandbox, setMacosSandbox] = createSignal(false);
  const [shareCaches, setShareCaches] = createSignal(true);
  const [customVault, setCustomVault] = createSignal("");
  const [opencodeBin, setOpencodeBin] = createSignal("");
  const [claudeBin, setClaudeBin] = createSignal("");
  const [codexBin, setCodexBin] = createSignal("");
  const [cursorBin, setCursorBin] = createSignal("");
  const [piBin, setPiBin] = createSignal("");
  const [showAdvanced, setShowAdvanced] = createSignal(false);
  const [cleaning, setCleaning] = createSignal(false);
  const [maintNotice, setMaintNotice] = createSignal<string | null>(null);
  const [saving, setSaving] = createSignal(false);
  const [errorMsg, setErrorMsg] = createSignal<string | null>(null);

  createEffect(() => {
    if (appStore.settingsModalOpen) {
      void refreshAllRuntimeStatuses();
      const proj = effectiveDispatchProject() ?? appStore.projects[0];
      const gs = appStore.globalSettings;
      setSelectedProjectId(proj?.id ?? "");
      setInstructions(proj?.coordinator_instructions ?? "");
      setAdapterOverride(proj?.adapter_override ?? "");
      setDefaultAdapter((gs?.default_adapter ?? "opencode") as AdapterKind);
      setPermissionPolicy(gs?.permission_policy ?? "guardrail");
      setWorkspaceMode(gs?.default_workspace_mode ?? "worktree");
      setDiskLimitMb(gs?.default_disk_limit_mb ?? 1024);
      setTimeoutSecs(gs?.default_timeout_secs ?? 600);
      setMaxErrors(gs?.default_max_errors ?? 3);
      setMacosSandbox(Boolean(gs?.macos_sandbox_enabled));
      setShareCaches(gs?.share_package_caches ?? true);
      setCustomVault((gs?.custom_vault_patterns ?? []).join(", "));
      setOpencodeBin(gs?.opencode_bin ?? "");
      setClaudeBin(gs?.claude_bin ?? "");
      setCodexBin(gs?.codex_bin ?? "");
      const gsExt = gs as unknown as { cursor_bin?: string; pi_bin?: string } | null;
      setCursorBin(gsExt?.cursor_bin ?? "");
      setPiBin(gsExt?.pi_bin ?? "");
      setShowAdvanced(false);
      setMaintNotice(null);
      setErrorMsg(null);
    }
  });

  const handleProjectChange = (pid: string) => {
    setSelectedProjectId(pid);
    const proj = projectById(pid);
    setInstructions(proj?.coordinator_instructions ?? "");
    setAdapterOverride(proj?.adapter_override ?? "");
  };

  const handleCleanOrphans = async () => {
    setCleaning(true);
    setMaintNotice(null);
    try {
      const [count, bytes] = await kerbApi.cleanOrphanWorktrees();
      const mb = Math.round(bytes / (1024 * 1024));
      setMaintNotice(
        count > 0
          ? `Cleaned ${count} orphan worktree(s) · reclaimed ${mb} MB`
          : "No orphan worktrees found.",
      );
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setCleaning(false);
    }
  };

  const handleSave = async () => {
    const pid = selectedProjectId() || appStore.projects[0]?.id || null;
    setSaving(true);
    setErrorMsg(null);
    try {
      if (pid) {
        await saveProjectAdapterOverride(
          pid,
          adapterOverride().trim() ? adapterOverride().trim() : null,
        );
      }
      const prev = appStore.globalSettings;
      await saveProjectAndGlobalSettings(pid, instructions(), {
        model_label: prev?.model_label ?? "Default",
        opencode_bin: opencodeBin(),
        default_disk_limit_mb: Math.max(64, Number(diskLimitMb()) || 1024),
        default_timeout_secs: Math.max(10, Number(timeoutSecs()) || 600),
        default_max_errors: Math.max(1, Number(maxErrors()) || 3),
        default_adapter: defaultAdapter() as never,
        claude_bin: claudeBin(),
        codex_bin: codexBin(),
        ...({ cursor_bin: cursorBin(), pi_bin: piBin() } as object),
        share_package_caches: shareCaches(),
        cargo_target_strategy: prev?.cargo_target_strategy ?? "shared",
        macos_sandbox_enabled: macosSandbox(),
        custom_vault_patterns: customVault()
          .split(/[,，]/)
          .map((s) => s.trim())
          .filter(Boolean),
        default_workspace_mode: workspaceMode(),
        worktree_setup_command: prev?.worktree_setup_command ?? "",
        permission_policy: permissionPolicy(),
      });
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const firstRt = () => {
    const p = projectById(selectedProjectId()) ?? appStore.projects[0];
    return (
      (p ? appStore.runtimeStatuses[p.id] : undefined) ??
      appStore.defaultRuntimeStatus ??
      undefined
    ) as ExtendedRuntimeStatus | undefined;
  };

  const detectedClis = () => {
    const rt = firstRt();
    return [
      { key: "codex", label: "Codex", ready: Boolean(rt?.codex_available), path: rt?.codex_path ?? null },
      { key: "claude_code", label: "Claude", ready: Boolean(rt?.claude_available), path: rt?.claude_path ?? null },
      { key: "opencode", label: "OpenCode", ready: Boolean(rt?.opencode_available), path: rt?.opencode_path ?? null },
      { key: "cursor", label: "Cursor", ready: Boolean(rt?.cursor_available), path: rt?.cursor_path ?? null },
      { key: "pi", label: "Pi", ready: Boolean(rt?.pi_available), path: rt?.pi_path ?? null },
      { key: "gemini", label: "Gemini", ready: Boolean(rt?.gemini_available), path: rt?.gemini_path ?? null },
    ];
  };

  return (
    <Show when={appStore.settingsModalOpen}>
      <div
        class="modal-backdrop"
        onClick={(e) => {
          if (e.target === e.currentTarget) setAppStore("settingsModalOpen", false);
        }}
      >
        <div class="modal settings-modal" style={{ width: "min(520px, 94vw)" }}>
          <div class="modal-header">
            <h2 class="modal-title">Settings</h2>
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => setAppStore("settingsModalOpen", false)}
            >
              Close <span class="kbd">ESC</span>
            </button>
          </div>

          <div class="settings-pane">
            {/* 0. Detected CLIs status strip */}
            <div class="field">
              <label class="field-label">Detected CLIs</label>
              <div class="cli-detect-grid">
                <For each={detectedClis()}>
                  {(cli) => (
                    <span
                      class={`cli-detect-chip ${cli.ready ? "ready" : "missing"}`}
                      title={cli.path ?? `${cli.label} not found in PATH`}
                    >
                      <span class="cli-detect-dot" aria-hidden="true" />
                      <AgentIcon kind={cli.key} size={12} />
                      <span>{cli.label}</span>
                    </span>
                  )}
                </For>
              </div>
            </div>

            {/* 1. Permission Policy */}
            <div class="field">
              <label class="field-label">Permission Policy</label>
              <select
                class="field-select"
                value={permissionPolicy()}
                onChange={(e) =>
                  setPermissionPolicy(
                    e.currentTarget.value as "guardrail" | "strict" | "bypass",
                  )
                }
              >
                <option value="guardrail">Guardrail (Recommended) — Auto-approve safe ops, block risks</option>
                <option value="strict">Strict — Ask before every command &amp; edit</option>
                <option value="bypass">Auto — Approve everything (worktree &amp; quota kept)</option>
              </select>
            </div>

            {/* 2. Default Agent & Workspace Mode */}
            <div style={{ display: "grid", "grid-template-columns": "1fr 1fr", gap: "10px" }}>
              <div class="field">
                <label class="field-label">Default Agent</label>
                <select
                  class="field-select"
                  value={defaultAdapter()}
                  onChange={(e) =>
                    setDefaultAdapter(e.currentTarget.value as AdapterKind)
                  }
                >
                  <option value="codex">
                    Codex {firstRt()?.codex_available ? "(Ready)" : "(Not Found)"}
                  </option>
                  <option value="claude_code">
                    Claude Code {firstRt()?.claude_available ? "(Ready)" : "(Not Found)"}
                  </option>
                  <option value="opencode">
                    OpenCode {firstRt()?.opencode_available ? "(Ready)" : "(Not Found)"}
                  </option>
                  <option value="cursor">
                    Cursor {firstRt()?.cursor_available ? "(Ready)" : "(Not Found)"}
                  </option>
                  <option value="pi">
                    Pi {firstRt()?.pi_available ? "(Ready)" : "(Not Found)"}
                  </option>
                </select>
              </div>

              <div class="field">
                <label class="field-label">Workspace Mode</label>
                <select
                  class="field-select"
                  value={workspaceMode()}
                  onChange={(e) =>
                    setWorkspaceMode(e.currentTarget.value as "worktree" | "direct")
                  }
                >
                  <option value="worktree">Worktree (Isolated)</option>
                  <option value="direct">Direct Checkout</option>
                </select>
              </div>
            </div>

            {/* 3. Appearance */}
            <div class="field">
              <label class="field-label">Appearance</label>
              <button
                type="button"
                class="btn"
                style={{ "justify-content": "space-between", padding: "0 12px" }}
                onClick={toggleTheme}
              >
                <span>{appStore.theme === "carbon" ? "Dark" : "Light"}</span>
                <span style={{ color: "var(--text-muted)", "font-size": "12px" }}>Switch</span>
              </button>
            </div>

            {/* 4. Optional Workspace Override */}
            <Show when={appStore.projects.length > 0}>
              <div class="settings-divider" />
              <div style={{ display: "grid", "grid-template-columns": "1fr 160px", gap: "10px" }}>
                <div class="field">
                  <label class="field-label">Workspace Override</label>
                  <select
                    class="field-select"
                    value={selectedProjectId()}
                    onChange={(e) => handleProjectChange(e.currentTarget.value)}
                  >
                    <For each={appStore.projects}>
                      {(p) => <option value={p.id}>{p.name}</option>}
                    </For>
                  </select>
                </div>
                <div class="field">
                  <label class="field-label">Agent Override</label>
                  <select
                    class="field-select"
                    value={adapterOverride()}
                    onChange={(e) => setAdapterOverride(e.currentTarget.value)}
                  >
                    <option value="">Follow Default</option>
                    <option value="codex">Codex</option>
                    <option value="claude_code">Claude Code</option>
                    <option value="opencode">OpenCode</option>
                    <option value="cursor">Cursor</option>
                    <option value="pi">Pi</option>
                  </select>
                </div>
              </div>

              <div class="field">
                <label class="field-label">Workspace Instructions</label>
                <textarea
                  class="field-textarea"
                  rows={2}
                  value={instructions()}
                  onInput={(e) => setInstructions(e.currentTarget.value)}
                  placeholder="Optional repo rules injected into tasks."
                />
              </div>
            </Show>

            {/* 5. Collapsed Advanced Section */}
            <div>
              <button
                type="button"
                class="timeline-toggle"
                onClick={() => setShowAdvanced((v) => !v)}
              >
                <span>{showAdvanced() ? "▾" : "▸"}</span>
                <span>Advanced</span>
              </button>

              <Show when={showAdvanced()}>
                <div class="settings-advanced-box">
                  <div style={{ display: "grid", "grid-template-columns": "1fr 1fr 1fr", gap: "8px" }}>
                    <div class="field">
                      <label class="field-label">Disk Quota (MB)</label>
                      <input
                        class="field-input mono"
                        type="number"
                        min={64}
                        value={diskLimitMb()}
                        onInput={(e) => setDiskLimitMb(Number(e.currentTarget.value))}
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Timeout (s)</label>
                      <input
                        class="field-input mono"
                        type="number"
                        min={10}
                        value={timeoutSecs()}
                        onInput={(e) => setTimeoutSecs(Number(e.currentTarget.value))}
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Max Errors</label>
                      <input
                        class="field-input mono"
                        type="number"
                        min={1}
                        value={maxErrors()}
                        onInput={(e) => setMaxErrors(Number(e.currentTarget.value))}
                      />
                    </div>
                  </div>

                  <div class="settings-toggle-row">
                    <label class="settings-check">
                      <input
                        type="checkbox"
                        checked={macosSandbox()}
                        onChange={(e) => setMacosSandbox(e.currentTarget.checked)}
                      />
                      <span>macOS Sandbox</span>
                    </label>
                    <label class="settings-check">
                      <input
                        type="checkbox"
                        checked={shareCaches()}
                        onChange={(e) => setShareCaches(e.currentTarget.checked)}
                      />
                      <span>Share Package Caches</span>
                    </label>
                  </div>

                  <div class="field">
                    <label class="field-label">Custom Guard Patterns</label>
                    <input
                      class="field-input mono"
                      type="text"
                      value={customVault()}
                      onInput={(e) => setCustomVault(e.currentTarget.value)}
                      placeholder="e.g. kubectl delete, DROP TABLE, prod-"
                    />
                  </div>

                  <div style={{ display: "grid", "grid-template-columns": "1fr", gap: "8px" }}>
                    <div class="field">
                      <label class="field-label">Codex Binary Path</label>
                      <input
                        class="field-input mono"
                        type="text"
                        value={codexBin()}
                        onInput={(e) => setCodexBin(e.currentTarget.value)}
                        placeholder="Auto-detect"
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Claude Binary Path</label>
                      <input
                        class="field-input mono"
                        type="text"
                        value={claudeBin()}
                        onInput={(e) => setClaudeBin(e.currentTarget.value)}
                        placeholder="Auto-detect"
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">OpenCode Binary Path</label>
                      <input
                        class="field-input mono"
                        type="text"
                        value={opencodeBin()}
                        onInput={(e) => setOpencodeBin(e.currentTarget.value)}
                        placeholder="Auto-detect"
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Cursor Binary Path</label>
                      <input
                        class="field-input mono"
                        type="text"
                        value={cursorBin()}
                        onInput={(e) => setCursorBin(e.currentTarget.value)}
                        placeholder="Auto-detect"
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Pi Binary Path</label>
                      <input
                        class="field-input mono"
                        type="text"
                        value={piBin()}
                        onInput={(e) => setPiBin(e.currentTarget.value)}
                        placeholder="Auto-detect"
                      />
                    </div>
                  </div>

                  <div class="settings-maint-row">
                    <button
                      type="button"
                      class="btn sm"
                      disabled={cleaning()}
                      onClick={() => void handleCleanOrphans()}
                    >
                      {cleaning() ? "Cleaning…" : "Clean Orphans"}
                    </button>
                    <Show when={maintNotice()}>
                      <span class="settings-maint-note">{maintNotice()}</span>
                    </Show>
                  </div>
                </div>
              </Show>
            </div>
          </div>

          <Show when={errorMsg()}>
            <div class="inline-error-box" role="alert">
              {errorMsg()}
            </div>
          </Show>

          <div class="modal-footer">
            <button
              type="button"
              class="btn ghost sm"
              onClick={() => setAppStore("settingsModalOpen", false)}
            >
              Cancel
            </button>
            <button
              type="button"
              class="btn primary sm"
              disabled={saving()}
              onClick={() => void handleSave()}
            >
              {saving() ? "Saving…" : "Save"}
            </button>
          </div>
        </div>
      </div>
    </Show>
  );
}

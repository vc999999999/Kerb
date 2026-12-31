import { errorMessage } from "../utils/errors";
import { createEffect, createSignal, For, Show } from "solid-js";
import { Check } from "lucide-solid";
import { isAdapterEnabled, toggleAdapterEnabled } from "../api/harness";
import { kerbApi } from "../api/kerb";
import { locale, setLocale, t, type Locale } from "../i18n";
import type { AdapterKind, RuntimeStatus } from "../types/protocol";
import { AgentIcon } from "./ui/AgentIcon";
import { createLaunchAction, LaunchButton } from "./ui/LaunchButton";
import { ModalShell } from "./ui/ModalShell";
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

type BinField = "codex_bin" | "claude_bin" | "opencode_bin" | "cursor_bin" | "pi_bin";

const CLI_DEFS: Array<{
  key: AdapterKind;
  label: string;
  binField: BinField;
  availKey: keyof RuntimeStatus;
  pathKey: keyof RuntimeStatus;
  labelEn: string;
  labelZh: string;
}> = [
  { key: "codex", label: "Codex", binField: "codex_bin", availKey: "codex_available", pathKey: "codex_path", labelEn: "Codex Binary Path", labelZh: "Codex 路径" },
  { key: "claude_code", label: "Claude", binField: "claude_bin", availKey: "claude_available", pathKey: "claude_path", labelEn: "Claude Binary Path", labelZh: "Claude 路径" },
  { key: "opencode", label: "OpenCode", binField: "opencode_bin", availKey: "opencode_available", pathKey: "opencode_path", labelEn: "OpenCode Binary Path", labelZh: "OpenCode 路径" },
  { key: "cursor", label: "Cursor", binField: "cursor_bin", availKey: "cursor_available", pathKey: "cursor_path", labelEn: "Cursor Binary Path", labelZh: "Cursor 路径" },
  { key: "pi", label: "Pi", binField: "pi_bin", availKey: "pi_available", pathKey: "pi_path", labelEn: "Pi Binary Path", labelZh: "Pi 路径" },
];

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
  const [bins, setBins] = createSignal<Record<BinField, string>>({
    opencode_bin: "",
    claude_bin: "",
    codex_bin: "",
    cursor_bin: "",
    pi_bin: "",
  });
  const [showAdvanced, setShowAdvanced] = createSignal(false);
  const [cleaning, setCleaning] = createSignal(false);
  const [maintNotice, setMaintNotice] = createSignal<string | null>(null);
  const [saving, setSaving] = createSignal(false);
  const saveAction = createLaunchAction(750);
  const [errorMsg, setErrorMsg] = createSignal<string | null>(null);

  createEffect(() => {
    if (appStore.settingsModalOpen) {
      saveAction.clearTimer();
      saveAction.setState("idle");
      void refreshAllRuntimeStatuses();
      const proj = effectiveDispatchProject() ?? appStore.projects[0];
      const gs = appStore.globalSettings;
      setSelectedProjectId(proj?.id ?? "");
      setInstructions(proj?.coordinator_instructions ?? "");
      setAdapterOverride(proj?.adapter_override ?? "");
      setDefaultAdapter(gs?.default_adapter ?? "opencode");
      setPermissionPolicy(gs?.permission_policy ?? "guardrail");
      setWorkspaceMode(gs?.default_workspace_mode ?? "worktree");
      setDiskLimitMb(gs?.default_disk_limit_mb ?? 1024);
      setTimeoutSecs(gs?.default_timeout_secs ?? 600);
      setMaxErrors(gs?.default_max_errors ?? 3);
      setMacosSandbox(Boolean(gs?.macos_sandbox_enabled));
      setShareCaches(gs?.share_package_caches ?? true);
      setCustomVault((gs?.custom_vault_patterns ?? []).join(", "));
      setBins({
        opencode_bin: gs?.opencode_bin ?? "",
        claude_bin: gs?.claude_bin ?? "",
        codex_bin: gs?.codex_bin ?? "",
        cursor_bin: gs?.cursor_bin ?? "",
        pi_bin: gs?.pi_bin ?? "",
      });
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
      setErrorMsg(errorMessage(err));
    } finally {
      setCleaning(false);
    }
  };

  const handleSave = async () => {
    const pid = selectedProjectId() || appStore.projects[0]?.id || null;
    setSaving(true);
    saveAction.setState("loading");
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
        ...bins(),
        default_disk_limit_mb: Math.max(64, Number(diskLimitMb()) || 1024),
        default_timeout_secs: Math.max(10, Number(timeoutSecs()) || 600),
        default_max_errors: Math.max(1, Number(maxErrors()) || 3),
        default_adapter: defaultAdapter(),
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
      saveAction.flashDone();
    } catch (err) {
      saveAction.setState("idle");
      setErrorMsg(errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  const firstRt = (): RuntimeStatus | undefined => {
    const p = projectById(selectedProjectId()) ?? appStore.projects[0];
    return (p ? appStore.runtimeStatuses[p.id] : undefined) ?? appStore.defaultRuntimeStatus ?? undefined;
  };

  const detectedClis = () => {
    const rt = firstRt();
    return [
      ...CLI_DEFS.map((d) => ({
        key: d.key,
        label: d.label,
        runnable: true,
        ready: Boolean(rt?.[d.availKey]),
        path: (rt?.[d.pathKey] as string | null | undefined) ?? null,
      })),
      {
        key: "gemini",
        label: "Gemini",
        runnable: false,
        ready: Boolean(rt?.gemini_available),
        path: rt?.gemini_path ?? null,
      },
    ];
  };

  const readyRunnableKeys = () =>
    detectedClis()
      .filter((c) => c.runnable && c.ready)
      .map((c) => c.key as AdapterKind);

  return (
    <ModalShell
      open={appStore.settingsModalOpen}
      onClose={() => setAppStore("settingsModalOpen", false)}
      class="settings-modal"
      width="min(520px, 94vw)"
      title={t("Settings", "设置")}
      footer={
        <>
          <button
            type="button"
            class="btn ghost sm"
            onClick={() => setAppStore("settingsModalOpen", false)}
          >
            {t("Cancel", "取消")}
          </button>
          <LaunchButton
            variant="approve"
            size="sm"
            state={saveAction.state()}
            label={t("Save", "保存")}
            loadingLabels={[t("Saving…", "保存中…")]}
            doneLabel={t("Saved", "已保存")}
            disabled={saving()}
            onClick={() => void handleSave()}
          />
        </>
      }
    >

          <div class="settings-pane">
            {/* 0. Local Agents visibility selector */}
            <div class="field">
              <div style={{ display: "flex", "align-items": "center", "justify-content": "space-between", gap: "8px" }}>
                <label class="field-label" style={{ margin: 0 }}>{t("Local Agents", "可用本地 Agent")}</label>
                <span style={{ "font-size": "11px", color: "var(--text-muted)" }}>
                  {t("Checked agents appear in dispatch", "勾选的 Agent 才会出现在派发栏")}
                </span>
              </div>
              <div class="cli-detect-grid">
                <For each={detectedClis()}>
                  {(cli) => {
                    const checked = () => cli.runnable && isAdapterEnabled(cli.key as AdapterKind);
                    return (
                      <Show
                        when={cli.runnable && cli.ready}
                        fallback={
                          <span
                            class={`cli-detect-chip ${cli.ready ? "ready" : "missing"}`}
                            title={cli.path ?? `${cli.label} ${t("not found in PATH", "未在 PATH 中找到")}`}
                          >
                            <span class="cli-detect-dot" aria-hidden="true" />
                            <AgentIcon kind={cli.key} size={12} />
                            <span>{cli.label}</span>
                          </span>
                        }
                      >
                        <button
                          type="button"
                          class={`cli-detect-chip ready interactive ${checked() ? "checked" : "unchecked"}`}
                          aria-pressed={checked()}
                          onClick={() => toggleAdapterEnabled(cli.key as AdapterKind, readyRunnableKeys())}
                          title={
                            checked()
                              ? t("Click to hide from dispatch bar", "点击在派发栏隐藏")
                              : t("Click to show in dispatch bar", "点击在派发栏显示")
                          }
                        >
                          <span class={`cli-check-box ${checked() ? "on" : ""}`} aria-hidden="true">
                            <Show when={checked()}>
                              <Check size={9} strokeWidth={3} />
                            </Show>
                          </span>
                          <AgentIcon kind={cli.key} size={12} />
                          <span>{cli.label}</span>
                        </button>
                      </Show>
                    );
                  }}
                </For>
              </div>
            </div>

            {/* 1. Permission Policy */}
            <div class="field">
              <label class="field-label">{t("Permission Policy", "权限策略")}</label>
              <select
                class="field-select"
                value={permissionPolicy()}
                onChange={(e) =>
                  setPermissionPolicy(
                    e.currentTarget.value as "guardrail" | "strict" | "bypass",
                  )
                }
              >
                <option value="guardrail">
                  {t(
                    "Guardrail (Recommended) — Auto-approve safe ops, block risks",
                    "护栏模式（推荐）— 自动放行安全操作，拦截高危",
                  )}
                </option>
                <option value="strict">
                  {t(
                    "Strict — Ask before every command & edit",
                    "严格模式 — 每次命令和修改前均询问",
                  )}
                </option>
                <option value="bypass">
                  {t(
                    "Auto — Approve everything (worktree & quota kept)",
                    "全自动 — 放行所有操作（保留 Worktree 与配额保护）",
                  )}
                </option>
              </select>
            </div>

            {/* 2. Default Agent & Workspace Mode */}
            <div style={{ display: "grid", "grid-template-columns": "1fr 1fr", gap: "10px" }}>
              <div class="field">
                <label class="field-label">{t("Default Agent", "默认 Agent")}</label>
                <select
                  class="field-select"
                  value={defaultAdapter()}
                  onChange={(e) =>
                    setDefaultAdapter(e.currentTarget.value as AdapterKind)
                  }
                >
                  <option value="codex">
                    Codex {firstRt()?.codex_available ? t("(Ready)", "(就绪)") : t("(Not Found)", "(未找到)")}
                  </option>
                  <option value="claude_code">
                    Claude Code {firstRt()?.claude_available ? t("(Ready)", "(就绪)") : t("(Not Found)", "(未找到)")}
                  </option>
                  <option value="opencode">
                    OpenCode {firstRt()?.opencode_available ? t("(Ready)", "(就绪)") : t("(Not Found)", "(未找到)")}
                  </option>
                  <option value="cursor">
                    Cursor {firstRt()?.cursor_available ? t("(Ready)", "(就绪)") : t("(Not Found)", "(未找到)")}
                  </option>
                  <option value="pi">
                    Pi {firstRt()?.pi_available ? t("(Ready)", "(就绪)") : t("(Not Found)", "(未找到)")}
                  </option>
                </select>
              </div>

              <div class="field">
                <label class="field-label">{t("Workspace Mode", "工作区模式")}</label>
                <select
                  class="field-select"
                  value={workspaceMode()}
                  onChange={(e) =>
                    setWorkspaceMode(e.currentTarget.value as "worktree" | "direct")
                  }
                >
                  <option value="worktree">{t("Worktree (Isolated)", "Worktree（隔离）")}</option>
                  <option value="direct">{t("Direct Checkout", "当前目录直接修改")}</option>
                </select>
              </div>
            </div>

            {/* 3. Language & Appearance */}
            <div style={{ display: "grid", "grid-template-columns": "1fr 1fr", gap: "10px" }}>
              <div class="field">
                <label class="field-label">{t("Language", "语言")}</label>
                <select
                  class="field-select"
                  value={locale()}
                  onChange={(e) => setLocale(e.currentTarget.value as Locale)}
                >
                  <option value="en">English</option>
                  <option value="zh">中文</option>
                </select>
              </div>

              <div class="field">
                <label class="field-label">{t("Appearance", "外观")}</label>
                <button
                  type="button"
                  class="btn"
                  style={{ "justify-content": "space-between", padding: "0 12px" }}
                  onClick={toggleTheme}
                >
                  <span>{appStore.theme === "carbon" ? t("Dark", "暗色") : t("Light", "浅色")}</span>
                  <span style={{ color: "var(--text-muted)", "font-size": "12px" }}>{t("Switch", "切换")}</span>
                </button>
              </div>
            </div>

            {/* 4. Optional Workspace Override */}
            <Show when={appStore.projects.length > 0}>
              <div class="settings-divider" />
              <div style={{ display: "grid", "grid-template-columns": "1fr 160px", gap: "10px" }}>
                <div class="field">
                  <label class="field-label">{t("Workspace Override", "工作区单独配置")}</label>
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
                  <label class="field-label">{t("Agent Override", "指定 Agent")}</label>
                  <select
                    class="field-select"
                    value={adapterOverride()}
                    onChange={(e) => setAdapterOverride(e.currentTarget.value)}
                  >
                    <option value="">{t("Follow Default", "跟随默认")}</option>
                    <option value="codex">Codex</option>
                    <option value="claude_code">Claude Code</option>
                    <option value="opencode">OpenCode</option>
                    <option value="cursor">Cursor</option>
                    <option value="pi">Pi</option>
                  </select>
                </div>
              </div>

              <div class="field">
                <label class="field-label">{t("Workspace Instructions", "工作区指令")}</label>
                <textarea
                  class="field-textarea"
                  rows={2}
                  value={instructions()}
                  onInput={(e) => setInstructions(e.currentTarget.value)}
                  placeholder={t("Optional repo rules injected into tasks.", "可选：注入到该工作区任务中的规则说明。")}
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
                <span>{t("Advanced", "高级设置")}</span>
              </button>

              <Show when={showAdvanced()}>
                <div class="settings-advanced-box">
                  <div style={{ display: "grid", "grid-template-columns": "1fr 1fr 1fr", gap: "8px" }}>
                    <div class="field">
                      <label class="field-label">{t("Disk Quota (MB)", "磁盘配额 (MB)")}</label>
                      <input
                        class="field-input mono"
                        type="number"
                        min={64}
                        value={diskLimitMb()}
                        onInput={(e) => setDiskLimitMb(Number(e.currentTarget.value))}
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">{t("Timeout (s)", "超时时间 (秒)")}</label>
                      <input
                        class="field-input mono"
                        type="number"
                        min={10}
                        value={timeoutSecs()}
                        onInput={(e) => setTimeoutSecs(Number(e.currentTarget.value))}
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">{t("Max Errors", "最大连续报错")}</label>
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
                      <span>{t("macOS Sandbox", "macOS 沙盒")}</span>
                    </label>
                    <label class="settings-check">
                      <input
                        type="checkbox"
                        checked={shareCaches()}
                        onChange={(e) => setShareCaches(e.currentTarget.checked)}
                      />
                      <span>{t("Share Package Caches", "共享依赖缓存")}</span>
                    </label>
                  </div>

                  <div class="field">
                    <label class="field-label">{t("Custom Guard Patterns", "自定义高危拦截规则")}</label>
                    <input
                      class="field-input mono"
                      type="text"
                      value={customVault()}
                      onInput={(e) => setCustomVault(e.currentTarget.value)}
                      placeholder={t("e.g. kubectl delete, DROP TABLE, prod-", "例如：kubectl delete, DROP TABLE, prod-")}
                    />
                  </div>

                  <div style={{ display: "grid", "grid-template-columns": "1fr", gap: "8px" }}>
                    <For each={CLI_DEFS}>
                      {(def) => (
                        <div class="field">
                          <label class="field-label">{t(def.labelEn, def.labelZh)}</label>
                          <input
                            class="field-input mono"
                            type="text"
                            value={bins()[def.binField]}
                            onInput={(e) =>
                              setBins((prev) => ({ ...prev, [def.binField]: e.currentTarget.value }))
                            }
                            placeholder={t("Auto-detect", "自动检测")}
                          />
                        </div>
                      )}
                    </For>
                  </div>

                  <div class="settings-maint-row">
                    <button
                      type="button"
                      class="btn sm"
                      disabled={cleaning()}
                      onClick={() => void handleCleanOrphans()}
                    >
                      {cleaning() ? t("Cleaning…", "清理中…") : t("Clean Orphans", "清理孤儿目录")}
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
    </ModalShell>
  );
}

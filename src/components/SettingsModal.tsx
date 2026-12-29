import { createEffect, createSignal, For, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import {
  appStore,
  effectiveDispatchProject,
  projectById,
  saveProjectAdapterOverride,
  saveProjectAndGlobalSettings,
  setAppStore,
  toggleTheme,
} from "../store/appStore";
import { formatMB } from "../types/protocol";

type SettingsTab = "general" | "safety" | "project";

export function SettingsModal() {
  const [tab, setTab] = createSignal<SettingsTab>("general");
  const [selectedProjectId, setSelectedProjectId] = createSignal("");
  const [instructions, setInstructions] = createSignal("");
  const [adapterOverride, setAdapterOverride] = createSignal("");
  const [modelLabel, setModelLabel] = createSignal("");
  const [defaultAdapter, setDefaultAdapter] = createSignal<"opencode" | "claude_code" | "codex">("opencode");
  const [opencodeBin, setOpencodeBin] = createSignal("");
  const [claudeBin, setClaudeBin] = createSignal("");
  const [codexBin, setCodexBin] = createSignal("");
  const [showBinOverrides, setShowBinOverrides] = createSignal(false);
  const [shareCaches, setShareCaches] = createSignal(true);
  const [cargoStrategy, setCargoStrategy] = createSignal<"shared" | "isolated">("shared");
  const [macosSandbox, setMacosSandbox] = createSignal(false);
  const [customVault, setCustomVault] = createSignal("");
  const [workspaceMode, setWorkspaceMode] = createSignal<"worktree" | "direct">("worktree");
  const [setupCommand, setSetupCommand] = createSignal("");
  const [diskMB, setDiskMB] = createSignal(1024);
  const [timeoutSecs, setTimeoutSecs] = createSignal(600);
  const [maxErrors, setMaxErrors] = createSignal(3);
  const [saving, setSaving] = createSignal(false);
  const [errorMsg, setErrorMsg] = createSignal<string | null>(null);
  const [maintNotice, setMaintNotice] = createSignal<string | null>(null);

  createEffect(() => {
    if (appStore.settingsModalOpen) {
      const proj = effectiveDispatchProject() ?? appStore.projects[0];
      setTab("general");
      setSelectedProjectId(proj?.id ?? "");
      setInstructions(proj?.coordinator_instructions ?? "");
      setAdapterOverride(proj?.adapter_override ?? "");
      setModelLabel(
        appStore.globalSettings?.model_label ?? "全局默认配置",
      );
      setDefaultAdapter(appStore.globalSettings?.default_adapter ?? "opencode");
      setOpencodeBin(appStore.globalSettings?.opencode_bin ?? "");
      setClaudeBin(appStore.globalSettings?.claude_bin ?? "");
      setCodexBin(appStore.globalSettings?.codex_bin ?? "");
      setShowBinOverrides(
        Boolean(
          appStore.globalSettings?.opencode_bin ||
            appStore.globalSettings?.claude_bin ||
            appStore.globalSettings?.codex_bin,
        ),
      );
      setShareCaches(appStore.globalSettings?.share_package_caches ?? true);
      setCargoStrategy(appStore.globalSettings?.cargo_target_strategy ?? "shared");
      setMacosSandbox(appStore.globalSettings?.macos_sandbox_enabled ?? false);
      setCustomVault((appStore.globalSettings?.custom_vault_patterns ?? []).join(", "));
      setWorkspaceMode(appStore.globalSettings?.default_workspace_mode ?? "worktree");
      setSetupCommand(appStore.globalSettings?.worktree_setup_command ?? "");
      setDiskMB(appStore.globalSettings?.default_disk_limit_mb ?? 1024);
      setTimeoutSecs(appStore.globalSettings?.default_timeout_secs ?? 600);
      setMaxErrors(appStore.globalSettings?.default_max_errors ?? 3);
      setErrorMsg(null);
      setMaintNotice(null);
    }
  });

  const handleProjectChange = (pid: string) => {
    setSelectedProjectId(pid);
    const proj = projectById(pid);
    setInstructions(proj?.coordinator_instructions ?? "");
    setAdapterOverride(proj?.adapter_override ?? "");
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
      await saveProjectAndGlobalSettings(pid, instructions(), {
        model_label: modelLabel(),
        opencode_bin: opencodeBin(),
        default_disk_limit_mb: Math.max(64, Number(diskMB()) || 1024),
        default_timeout_secs: Math.max(10, Number(timeoutSecs()) || 600),
        default_max_errors: Math.max(1, Number(maxErrors()) || 3),
        default_adapter: defaultAdapter(),
        claude_bin: claudeBin(),
        codex_bin: codexBin(),
        share_package_caches: shareCaches(),
        cargo_target_strategy: cargoStrategy(),
        macos_sandbox_enabled: macosSandbox(),
        custom_vault_patterns: customVault()
          .split(/[,，]/)
          .map((s) => s.trim())
          .filter(Boolean),
        default_workspace_mode: workspaceMode(),
        worktree_setup_command: setupCommand(),
      });
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const handleCleanOrphans = async () => {
    try {
      const orphans = await kerbApi.scanOrphanWorktrees();
      if (orphans.length === 0) {
        setMaintNotice("未发现孤儿 Worktree 目录。");
        return;
      }
      const [removed, freed] = await kerbApi.cleanOrphanWorktrees();
      setMaintNotice(`已清理 ${removed} 个孤儿 Worktree，释放 ${formatMB(freed)}。`);
    } catch (err) {
      setMaintNotice(`清理失败：${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const handleCompactCold = async () => {
    try {
      const report = await kerbApi.compactColdEvents(30);
      setMaintNotice(
        `已压缩 ${report.compacted_events} 条旧工具记录，节约 ${Math.round(report.saved_bytes / 1024)} KB。`,
      );
    } catch (err) {
      setMaintNotice(`压缩失败：${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const firstRt = () => {
    const p = projectById(selectedProjectId()) ?? appStore.projects[0];
    return (
      (p ? appStore.runtimeStatuses[p.id] : undefined) ??
      appStore.defaultRuntimeStatus ??
      undefined
    );
  };

  return (
    <Show when={appStore.settingsModalOpen}>
      <div
        class="modal-backdrop"
        onClick={(e) => {
          if (e.target === e.currentTarget) setAppStore("settingsModalOpen", false);
        }}
      >
        <div class="modal" style={{ width: "min(580px, 94vw)" }}>
          <div class="modal-header">
            <h2 class="modal-title">设置</h2>
            <button
              class="btn ghost sm"
              onClick={() => setAppStore("settingsModalOpen", false)}
            >
              关闭 <span class="kbd">ESC</span>
            </button>
          </div>

          <div class="settings-tabs" role="tablist">
            <button
              class={`settings-tab ${tab() === "general" ? "active" : ""}`}
              onClick={() => setTab("general")}
            >
              常规与 CLI
            </button>
            <button
              class={`settings-tab ${tab() === "safety" ? "active" : ""}`}
              onClick={() => setTab("safety")}
            >
              配额与安全
            </button>
            <button
              class={`settings-tab ${tab() === "project" ? "active" : ""}`}
              onClick={() => setTab("project")}
            >
              项目与维护
            </button>
          </div>

          <Show when={tab() === "general"}>
            <div class="settings-pane">
              <div style={{ display: "grid", "grid-template-columns": "1fr 1fr", gap: "10px" }}>
                <div class="field">
                  <label class="field-label">默认 Agent CLI</label>
                  <select
                    class="field-select"
                    value={defaultAdapter()}
                    onChange={(e) =>
                      setDefaultAdapter(
                        e.currentTarget.value as "opencode" | "claude_code" | "codex",
                      )
                    }
                  >
                    <option value="opencode">
                      OpenCode ACP {firstRt()?.opencode_available ? "（已就绪）" : "（未检测到）"}
                    </option>
                    <option value="claude_code">
                      Claude Code {firstRt()?.claude_available ? "（已就绪）" : "（未检测到）"}
                    </option>
                    <option value="codex">
                      Codex CLI {firstRt()?.codex_available ? "（已就绪）" : "（未检测到）"}
                    </option>
                  </select>
                </div>

                <div class="field">
                  <label class="field-label">界面外观</label>
                  <button
                    type="button"
                    class="btn"
                    style={{ "justify-content": "space-between", padding: "7px 10px" }}
                    onClick={toggleTheme}
                  >
                    <span>{appStore.theme === "carbon" ? "深色（Paseo Dark）" : "浅色（Paseo Light）"}</span>
                    <span style={{ color: "var(--text-muted)", "font-size": "11px" }}>切换</span>
                  </button>
                </div>
              </div>

              <div class="field">
                <label class="field-label">模型配置备注</label>
                <input
                  class="field-input"
                  type="text"
                  value={modelLabel()}
                  onInput={(e) => setModelLabel(e.currentTarget.value)}
                  placeholder="沿用 CLI 自身配置"
                />
              </div>

              <div>
                <button
                  type="button"
                  class="timeline-toggle"
                  onClick={() => setShowBinOverrides((v) => !v)}
                >
                  <span>{showBinOverrides() ? "▾" : "▸"}</span>
                  <span>自定义 CLI 可执行文件路径（可选）</span>
                </button>
                <Show when={showBinOverrides()}>
                  <div
                    style={{
                      display: "grid",
                      "grid-template-columns": "1fr",
                      gap: "8px",
                      "margin-top": "8px",
                    }}
                  >
                    <div class="field">
                      <label class="field-label">OpenCode 绝对路径</label>
                      <input
                        class="field-input mono"
                        type="text"
                        value={opencodeBin()}
                        onInput={(e) => setOpencodeBin(e.currentTarget.value)}
                        placeholder="留空则自动探测"
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Claude CLI 绝对路径</label>
                      <input
                        class="field-input mono"
                        type="text"
                        value={claudeBin()}
                        onInput={(e) => setClaudeBin(e.currentTarget.value)}
                        placeholder="留空则自动探测"
                      />
                    </div>
                    <div class="field">
                      <label class="field-label">Codex CLI 绝对路径</label>
                      <input
                        class="field-input mono"
                        type="text"
                        value={codexBin()}
                        onInput={(e) => setCodexBin(e.currentTarget.value)}
                        placeholder="留空则自动探测"
                      />
                    </div>
                  </div>
                </Show>
              </div>
            </div>
          </Show>

          <Show when={tab() === "safety"}>
            <div class="settings-pane">
              <div style={{ display: "grid", "grid-template-columns": "repeat(3, 1fr)", gap: "10px" }}>
                <div class="field">
                  <label class="field-label">磁盘软上限 (MB)</label>
                  <input
                    class="field-input mono"
                    type="number"
                    min={64}
                    value={diskMB()}
                    onInput={(e) => setDiskMB(Number(e.currentTarget.value))}
                  />
                </div>
                <div class="field">
                  <label class="field-label">单命令超时 (秒)</label>
                  <input
                    class="field-input mono"
                    type="number"
                    min={10}
                    value={timeoutSecs()}
                    onInput={(e) => setTimeoutSecs(Number(e.currentTarget.value))}
                  />
                </div>
                <div class="field">
                  <label class="field-label">连续报错熔断 (次)</label>
                  <input
                    class="field-input mono"
                    type="number"
                    min={1}
                    value={maxErrors()}
                    onInput={(e) => setMaxErrors(Number(e.currentTarget.value))}
                  />
                </div>
              </div>

              <div class="field">
                <label class="field-label">工作区隔离模式</label>
                <select
                  class="field-select"
                  value={workspaceMode()}
                  onChange={(e) =>
                    setWorkspaceMode(e.currentTarget.value as "worktree" | "direct")
                  }
                >
                  <option value="worktree">始终为任务创建独立 Worktree（推荐）</option>
                  <option value="direct">单任务直连主目录（并行时自动切 Worktree）</option>
                </select>
              </div>

              <div class="field">
                <label class="field-label">自定义高危拦截关键词（逗号分隔）</label>
                <input
                  class="field-input mono"
                  type="text"
                  value={customVault()}
                  onInput={(e) => setCustomVault(e.currentTarget.value)}
                  placeholder="例如：kubectl delete, terraform destroy"
                />
              </div>

              <label
                style={{
                  display: "flex",
                  gap: "8px",
                  "align-items": "center",
                  cursor: "pointer",
                  "font-size": "12.5px",
                  color: "var(--text-secondary)",
                }}
              >
                <input
                  type="checkbox"
                  checked={macosSandbox()}
                  onChange={(e) => setMacosSandbox(e.currentTarget.checked)}
                />
                <span>实验性：启用 macOS sandbox-exec 写隔离（仅允许写当前 Worktree 与 /tmp）</span>
              </label>
            </div>
          </Show>

          <Show when={tab() === "project"}>
            <div class="settings-pane">
              <Show
                when={appStore.projects.length > 0}
                fallback={
                  <div style={{ "font-size": "12.5px", color: "var(--text-muted)" }}>
                    尚未添加仓库。添加本地 Git 仓库后可单独配置项目指令与覆盖 Adapter。
                  </div>
                }
              >
                <div style={{ display: "grid", "grid-template-columns": "1fr 160px", gap: "10px" }}>
                  <div class="field">
                    <label class="field-label">选择仓库</label>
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
                    <label class="field-label">覆盖默认 CLI</label>
                    <select
                      class="field-select"
                      value={adapterOverride()}
                      onChange={(e) => setAdapterOverride(e.currentTarget.value)}
                    >
                      <option value="">跟随全局</option>
                      <option value="opencode">OpenCode</option>
                      <option value="claude_code">Claude Code</option>
                      <option value="codex">Codex CLI</option>
                    </select>
                  </div>
                </div>

                <div class="field">
                  <label class="field-label">仓库附加约束（自动附带给该仓库的新任务）</label>
                  <textarea
                    class="field-textarea"
                    rows={2}
                    value={instructions()}
                    onInput={(e) => setInstructions(e.currentTarget.value)}
                    placeholder="例如：优先复用已有工具函数，保持改动最小并附带测试结果。"
                  />
                </div>
              </Show>

              <div class="field">
                <label class="field-label">Worktree 依赖缓存策略</label>
                <label
                  style={{
                    display: "flex",
                    gap: "8px",
                    "align-items": "center",
                    cursor: "pointer",
                    "font-size": "12.5px",
                    color: "var(--text-secondary)",
                    "margin-bottom": "4px",
                  }}
                >
                  <input
                    type="checkbox"
                    checked={shareCaches()}
                    onChange={(e) => setShareCaches(e.currentTarget.checked)}
                  />
                  <span>复用宿主机 pnpm store / UV_CACHE_DIR / Cargo target</span>
                </label>
                <select
                  class="field-select"
                  value={cargoStrategy()}
                  onChange={(e) =>
                    setCargoStrategy(e.currentTarget.value as "shared" | "isolated")
                  }
                >
                  <option value="shared">Cargo 按项目共享 target 缓存（节省磁盘）</option>
                  <option value="isolated">Cargo 独立目录（完全隔离）</option>
                </select>
              </div>

              <div class="field">
                <label class="field-label">可信初始化程序（仓库外绝对路径，可选）</label>
                <input
                  class="field-input mono"
                  type="text"
                  value={setupCommand()}
                  onInput={(e) => setSetupCommand(e.currentTarget.value)}
                  placeholder="例如：~/.local/bin/kerb-setup"
                />
              </div>

              <div style={{ display: "flex", gap: "8px", "flex-wrap": "wrap", "align-items": "center" }}>
                <button class="btn sm" onClick={() => void handleCleanOrphans()}>
                  清理孤儿 Worktree
                </button>
                <button class="btn sm" onClick={() => void handleCompactCold()}>
                  压缩 30 天冷记录
                </button>
                <Show when={maintNotice()}>
                  <span style={{ "font-size": "12px", color: "var(--sig-done)" }}>
                    {maintNotice()}
                  </span>
                </Show>
              </div>
            </div>
          </Show>

          <Show when={errorMsg()}>
            <div class="inline-error-box" role="alert">
              {errorMsg()}
            </div>
          </Show>

          <div class="modal-footer">
            <button
              class="btn ghost"
              onClick={() => setAppStore("settingsModalOpen", false)}
            >
              取消
            </button>
            <button
              class="btn primary"
              disabled={saving()}
              onClick={() => void handleSave()}
            >
              {saving() ? "保存中..." : "保存设置"}
            </button>
          </div>
        </div>
      </div>
    </Show>
  );
}

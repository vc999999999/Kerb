import { createEffect, createSignal, For, Show } from "solid-js";
import { kerbApi } from "../api/kerb";
import {
  appStore,
  effectiveDispatchProject,
  projectById,
  saveProjectAdapterOverride,
  saveProjectAndGlobalSettings,
  setAppStore,
} from "../store/appStore";
import { formatMB } from "../types/protocol";

export function SettingsModal() {
  const [selectedProjectId, setSelectedProjectId] = createSignal("");
  const [instructions, setInstructions] = createSignal("");
  const [adapterOverride, setAdapterOverride] = createSignal("");
  const [modelLabel, setModelLabel] = createSignal("");
  const [defaultAdapter, setDefaultAdapter] = createSignal<"opencode" | "claude_code" | "codex">("opencode");
  const [opencodeBin, setOpencodeBin] = createSignal("");
  const [claudeBin, setClaudeBin] = createSignal("");
  const [codexBin, setCodexBin] = createSignal("");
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
      setSelectedProjectId(proj?.id ?? "");
      setInstructions(proj?.coordinator_instructions ?? "");
      setAdapterOverride(proj?.adapter_override ?? "");
      setModelLabel(
        appStore.globalSettings?.model_label ??
          "全局统一配置 (OpenCode CLI 默认)",
      );
      setDefaultAdapter(appStore.globalSettings?.default_adapter ?? "opencode");
      setOpencodeBin(appStore.globalSettings?.opencode_bin ?? "");
      setClaudeBin(appStore.globalSettings?.claude_bin ?? "");
      setCodexBin(appStore.globalSettings?.codex_bin ?? "");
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
    const pid = selectedProjectId() || appStore.projects[0]?.id;
    if (!pid) return;
    setSaving(true);
    setErrorMsg(null);
    try {
      await saveProjectAdapterOverride(
        pid,
        adapterOverride().trim() ? adapterOverride().trim() : null,
      );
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
        `冷数据压缩完成：裁剪 ${report.compacted_events} 条旧工具批明细，节约 ${Math.round(report.saved_bytes / 1024)} KB。`,
      );
    } catch (err) {
      setMaintNotice(`压缩失败：${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const fieldStyle = {
    width: "100%",
    padding: "6px 9px",
    background: "var(--bg-canvas)",
    border: "1px solid var(--border-strong)",
    color: "var(--text-primary)",
    "font-family": "var(--font-mono)",
    "font-size": "12px",
    outline: "none",
  };

  const labelStyle = {
    "font-family": "var(--font-mono)",
    "font-size": "10.5px",
    color: "var(--text-secondary)",
    "text-transform": "uppercase" as const,
  };

  const firstRt = () => {
    const p = projectById(selectedProjectId()) ?? appStore.projects[0];
    return p ? appStore.runtimeStatuses[p.id] : undefined;
  };

  return (
    <Show when={appStore.settingsModalOpen}>
      <div
        class="modal-backdrop"
        onClick={(e) => {
          if (e.target === e.currentTarget) setAppStore("settingsModalOpen", false);
        }}
      >
        <div
          class="modal"
          style={{
            "border-color": "var(--border-focus)",
            width: "min(620px, 94vw)",
            "max-height": "90vh",
            "overflow-y": "auto",
          }}
        >
          <div class="mono" style={{ "font-weight": "700" }}>
            [COORDINATOR // ADAPTERS // SECURITY // MAINTENANCE]
          </div>

          <Show when={appStore.projects.length > 0}>
            <div style={{ display: "grid", "grid-template-columns": "1fr 180px", gap: "8px" }}>
              <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
                <span style={labelStyle}>目标项目（按项目独立保存主控指令）</span>
                <select
                  value={selectedProjectId()}
                  onChange={(e) => handleProjectChange(e.currentTarget.value)}
                  style={fieldStyle}
                >
                  <For each={appStore.projects}>
                    {(p) => <option value={p.id}>{p.name} ({p.repo_path})</option>}
                  </For>
                </select>
              </div>
              <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
                <span style={labelStyle}>项目 Adapter 覆盖</span>
                <select
                  value={adapterOverride()}
                  onChange={(e) => setAdapterOverride(e.currentTarget.value)}
                  style={fieldStyle}
                >
                  <option value="">跟随全局默认</option>
                  <option value="opencode">OpenCode ACP</option>
                  <option value="claude_code">Claude Code</option>
                  <option value="codex">Codex CLI</option>
                </select>
              </div>
            </div>
          </Show>

          <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
            <span style={labelStyle}>项目主控指令（自动注入新派发的 Worker 任务）</span>
            <textarea
              rows={2}
              value={instructions()}
              onInput={(e) => setInstructions(e.currentTarget.value)}
              style={{
                ...fieldStyle,
                "font-family": "var(--font-sans)",
                resize: "vertical",
              }}
              placeholder="例如：优先复用已有 helper；保持改动最小；汇报限 3 句以内。"
            />
          </div>

          <div style={{ display: "grid", "grid-template-columns": "180px 1fr", gap: "8px" }}>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <span style={labelStyle}>全局默认 Adapter</span>
              <select
                value={defaultAdapter()}
                onChange={(e) =>
                  setDefaultAdapter(e.currentTarget.value as "opencode" | "claude_code" | "codex")
                }
                style={fieldStyle}
              >
                <option value="opencode">
                  OpenCode ACP {firstRt()?.opencode_available ? "✓" : "✗"}
                </option>
                <option value="claude_code">
                  Claude Code {firstRt()?.claude_available ? "✓" : "✗"}
                </option>
                <option value="codex">
                  Codex CLI {firstRt()?.codex_available ? "✓" : "✗"}
                </option>
              </select>
            </div>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <span style={labelStyle}>全局统一模型标签</span>
              <input
                type="text"
                value={modelLabel()}
                onInput={(e) => setModelLabel(e.currentTarget.value)}
                style={fieldStyle}
              />
            </div>
          </div>

          <div style={{ display: "grid", "grid-template-columns": "repeat(3, 1fr)", gap: "8px" }}>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <span style={labelStyle}>OpenCode 路径覆盖</span>
              <input
                type="text"
                value={opencodeBin()}
                onInput={(e) => setOpencodeBin(e.currentTarget.value)}
                style={fieldStyle}
                placeholder="自动探测"
              />
            </div>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <span style={labelStyle}>Claude CLI 路径覆盖</span>
              <input
                type="text"
                value={claudeBin()}
                onInput={(e) => setClaudeBin(e.currentTarget.value)}
                style={fieldStyle}
                placeholder="自动探测"
              />
            </div>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <span style={labelStyle}>Codex CLI 路径覆盖</span>
              <input
                type="text"
                value={codexBin()}
                onInput={(e) => setCodexBin(e.currentTarget.value)}
                style={fieldStyle}
                placeholder="自动探测"
              />
            </div>
          </div>

          <div style={{ display: "grid", "grid-template-columns": "repeat(3, 1fr)", gap: "8px" }}>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <span style={labelStyle}>磁盘软配额 (MB)</span>
              <input
                type="number"
                min={64}
                value={diskMB()}
                onInput={(e) => setDiskMB(Number(e.currentTarget.value))}
                style={fieldStyle}
              />
            </div>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <span style={labelStyle}>命令超时 (秒)</span>
              <input
                type="number"
                min={10}
                value={timeoutSecs()}
                onInput={(e) => setTimeoutSecs(Number(e.currentTarget.value))}
                style={fieldStyle}
              />
            </div>
            <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
              <span style={labelStyle}>连续报错熔断 (次)</span>
              <input
                type="number"
                min={1}
                value={maxErrors()}
                onInput={(e) => setMaxErrors(Number(e.currentTarget.value))}
                style={fieldStyle}
              />
            </div>
          </div>

          <div
            class="code-box"
            style={{
              display: "flex",
              "flex-direction": "column",
              gap: "8px",
              "font-size": "11.5px",
            }}
          >
            <label style={{ display: "flex", gap: "8px", "align-items": "center", cursor: "pointer" }}>
              <input
                type="checkbox"
                checked={shareCaches()}
                onChange={(e) => setShareCaches(e.currentTarget.checked)}
              />
              <span>启用依赖缓存复用（共享 CARGO_TARGET_DIR / pnpm store / UV_CACHE_DIR）</span>
            </label>
            <label style={{ display: "flex", gap: "8px", "align-items": "center", cursor: "pointer" }}>
              <input
                type="checkbox"
                checked={macosSandbox()}
                onChange={(e) => setMacosSandbox(e.currentTarget.checked)}
              />
              <span>实验性：启用 macOS sandbox-exec 写权限隔离（仅限 Worktree / tmp）</span>
            </label>
            <div style={{ display: "grid", "grid-template-columns": "220px 1fr", gap: "8px", "margin-top": "4px" }}>
              <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
                <span style={labelStyle}>CARGO_TARGET_DIR 策略</span>
                <select
                  value={cargoStrategy()}
                  onChange={(e) =>
                    setCargoStrategy(e.currentTarget.value as "shared" | "isolated")
                  }
                  style={fieldStyle}
                >
                  <option value="shared">按项目共享 target 缓存（省 80% 磁盘）</option>
                  <option value="isolated">独立目录（隔离最稳）</option>
                </select>
              </div>
              <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
                <span style={labelStyle}>自定义 Vault Guard 拦截规则（逗号分隔）</span>
                <input
                  type="text"
                  value={customVault()}
                  onInput={(e) => setCustomVault(e.currentTarget.value)}
                  style={fieldStyle}
                  placeholder="例如：kubectl delete, terraform destroy"
                />
              </div>
            </div>
            <div style={{ display: "grid", "grid-template-columns": "220px 1fr", gap: "8px", "margin-top": "4px" }}>
              <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
                <span style={labelStyle}>工作区隔离模式</span>
                <select
                  value={workspaceMode()}
                  onChange={(e) =>
                    setWorkspaceMode(e.currentTarget.value as "worktree" | "direct")
                  }
                  style={fieldStyle}
                >
                  <option value="worktree">默认独立 Worktree 隔离</option>
                  <option value="direct">单任务直连主目录（并行自动切 Worktree）</option>
                </select>
              </div>
              <div style={{ display: "flex", "flex-direction": "column", gap: "4px" }}>
                <span style={labelStyle}>Worktree 初始化 Setup Hook（失败自动回滚）</span>
                <input
                  type="text"
                  value={setupCommand()}
                  onInput={(e) => setSetupCommand(e.currentTarget.value)}
                  style={fieldStyle}
                  placeholder='例如：cp "$KERB_ROOT_PATH/.env" . 2>/dev/null || true'
                />
              </div>
            </div>
          </div>

          <div style={{ display: "flex", "align-items": "center", gap: "8px", "flex-wrap": "wrap" }}>
            <button class="btn ghost" onClick={() => void handleCleanOrphans()}>
              扫描并清理孤儿 Worktree
            </button>
            <button class="btn ghost" onClick={() => void handleCompactCold()}>
              压缩 30 天冷事件明细
            </button>
            <Show when={maintNotice()}>
              <span class="mono" style={{ "font-size": "11px", color: "var(--sig-done)" }}>
                {maintNotice()}
              </span>
            </Show>
          </div>

          <Show when={errorMsg()}>
            <div
              class="mono"
              style={{ "font-size": "11px", color: "var(--sig-blocked)" }}
            >
              ERR: {errorMsg()}
            </div>
          </Show>

          <div style={{ display: "flex", "justify-content": "flex-end", gap: "8px" }}>
            <button
              class="btn ghost"
              onClick={() => setAppStore("settingsModalOpen", false)}
            >
              取消 <span class="kbd">ESC</span>
            </button>
            <button
              class="btn primary"
              disabled={saving()}
              onClick={() => void handleSave()}
            >
              {saving() ? "保存中..." : "保存并持久化"}
            </button>
          </div>
        </div>
      </div>
    </Show>
  );
}

import {
  Check,
  ChevronDown,
  MoreHorizontal,
} from "lucide-solid";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import { openHarnessDnaModal } from "../api/harness";
import { kerbApi } from "../api/kerb";
import { locale, setLocale, t } from "../i18n";
import { PhIcon } from "./ui/PhIcon";
import {
  activeProject,
  appStore,
  isProjectLive,
  openQuickDispatch,
  openSettings,
  projectTaskCounts,
  requestComposerFocus,
  runningTasks,
  setActiveProject,
  setAppStore,
  showActionError,
  simulateAlert,
  toggleTheme,
} from "../store/appStore";

export function AmbientPill() {
  let headerRef: HTMLElement | undefined;
  let pulseTimer: number | undefined;
  const [policySaving, setPolicySaving] = createSignal(false);
  const [policyPulse, setPolicyPulse] = createSignal(false);

  onCleanup(() => {
    if (pulseTimer !== undefined) window.clearTimeout(pulseTimer);
  });

  createEffect(() => {
    if (!appStore.ambientPopover) return;
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node | null;
      if (target && headerRef && !headerRef.contains(target)) {
        setAppStore("ambientPopover", null);
      }
    };
    window.addEventListener("mousedown", onDown);
    onCleanup(() => window.removeEventListener("mousedown", onDown));
  });

  const policyOpen = () => appStore.ambientPopover === "policy";

  const togglePopover = (name: "repo" | "demo" | "policy") => {
    setAppStore("ambientPopover", (cur) => (cur === name ? null : name));
  };

  const currentPolicy = () =>
    (appStore.globalSettings?.permission_policy ?? "guardrail") as "guardrail" | "strict" | "bypass";

  const selectPolicy = async (next: "guardrail" | "strict" | "bypass") => {
    setAppStore("ambientPopover", null);
    if (next === currentPolicy() || policySaving()) return;
    setPolicySaving(true);
    try {
      const base = appStore.globalSettings ?? (await kerbApi.getGlobalSettings());
      const res = await kerbApi.updateGlobalSettings({
        ...base,
        permission_policy: next,
      });
      setAppStore("globalSettings", res.global_settings);
      setPolicyPulse(true);
      if (pulseTimer !== undefined) window.clearTimeout(pulseTimer);
      pulseTimer = window.setTimeout(() => setPolicyPulse(false), 520);
    } catch (err) {
      // Without this the badge silently keeps the old policy while the user believes it switched.
      showActionError(err);
    } finally {
      setPolicySaving(false);
    }
  };

  const policyOptions: Array<{
    value: "guardrail" | "strict" | "bypass";
    labelEn: string;
    labelZh: string;
    descEn: string;
    descZh: string;
  }> = [
    {
      value: "guardrail",
      labelEn: "Guardrail",
      labelZh: "护栏",
      descEn: "Auto-allow safe reads & tests, prompt on risky ops",
      descZh: "安全操作自动放行，高危操作弹审批",
    },
    {
      value: "strict",
      labelEn: "Strict",
      labelZh: "严格",
      descEn: "Prompt before every write, install, or shell change",
      descZh: "每次写入、安装或命令执行都先确认",
    },
    {
      value: "bypass",
      labelEn: "Auto",
      labelZh: "全自动",
      descEn: "Skip prompts except the immutable safety floor",
      descZh: "除不可逾越的安全底线外自动放行",
    },
  ];

  const scopeLabel = () => {
    const ap = activeProject();
    if (ap) return ap.name;
    if (appStore.projects.length === 1) return appStore.projects[0].name;
    return t("All", "全部");
  };

  const scopeLive = () => {
    const ap = activeProject();
    if (ap) return isProjectLive(ap.id);
    if (appStore.projects.length === 1) return isProjectLive(appStore.projects[0].id);
    return appStore.projects.some((p) => isProjectLive(p.id));
  };

  const canSimulateDone = () => runningTasks()[0] ?? null;

  const policyBadge = () => {
    const p = appStore.globalSettings?.permission_policy ?? "guardrail";
    if (p === "strict") return { label: t("Strict", "严格"), cls: "strict" };
    if (p === "bypass") return { label: t("Auto", "全自动"), cls: "bypass" };
    return { label: t("Guardrail", "护栏"), cls: "guardrail" };
  };

  return (
    <div class="ambient-bar-wrap">
      <header class="ambient-header" ref={headerRef} aria-label="Kerb toolbar">
        {/* Left: Brand + Single Workspace Scope Dropdown */}
        <div class="ambient-header-left">
          <span
            class="brand ambient-brand"
            onClick={() => setAppStore("ambientPopover", null)}
            title="Kerb"
          >
            <span>Kerb</span>
            <Show when={appStore.mode === "demo"}>
              <span class="mode-chip">{t("Demo", "演示")}</span>
            </Show>
          </span>

          <Show when={appStore.projects.length > 0 || appStore.mode === "live"}>
            <span class="ambient-sep" aria-hidden="true" />
          </Show>

          <Show
            when={appStore.projects.length > 0}
            fallback={
              <Show when={appStore.mode === "live"}>
                <button
                  type="button"
                  class="ambient-ws-add-pill"
                  onClick={() => setAppStore("repoModalOpen", true)}
                >
                  {t("+ Folder", "+ 添加目录")}
                </button>
              </Show>
            }
          >
            <div class="ambient-anchor">
              <button
                type="button"
                class={`ambient-repo-btn ${appStore.ambientPopover === "repo" ? "active" : ""}`}
                onClick={() => togglePopover("repo")}
                title={activeProject()?.repo_path ?? t("Switch workspace", "切换工作区")}
                aria-expanded={appStore.ambientPopover === "repo"}
              >
                <span class={`proj-dot ${scopeLive() ? "live" : ""}`} />
                <span class="ambient-repo-label">{scopeLabel()}</span>
                <ChevronDown size={13} strokeWidth={2} class="ambient-caret" />
              </button>

              <Show when={appStore.ambientPopover === "repo"}>
                <div class="ambient-popover repo-popover" role="menu">
                  <Show when={appStore.projects.length > 1}>
                    <button
                      type="button"
                      class={`menu-item ${appStore.activeProjectId === "all" ? "selected" : ""}`}
                      onClick={() => {
                        setActiveProject("all");
                        setAppStore("ambientPopover", null);
                      }}
                    >
                      <span>{t("All Folders", "全部目录")}</span>
                      <span class="mono" style={{ "font-size": "11px", color: "var(--text-muted)" }}>
                        {appStore.projects.length}
                      </span>
                    </button>
                    <div class="menu-sep" />
                  </Show>
                  <For each={appStore.projects}>
                    {(proj) => {
                      const counts = () => projectTaskCounts(proj.id);
                      const selected = () =>
                        appStore.projects.length === 1 || appStore.activeProjectId === proj.id;
                      return (
                        <div class={`repo-popover-row ${selected() ? "selected" : ""}`}>
                          <button
                            type="button"
                            class="menu-item repo-popover-select"
                            onClick={() => {
                              setActiveProject(proj.id);
                              setAppStore("ambientPopover", null);
                            }}
                            title={proj.repo_path}
                          >
                            <span class="ambient-menu-name">
                              <span class={`proj-dot ${isProjectLive(proj.id) ? "live" : ""}`} />
                              <span>{proj.name}</span>
                            </span>
                            <span class="ambient-ws-counts mono">
                              <Show when={counts().decision > 0}>
                                <span class="ws-count-dot decision">{counts().decision}</span>
                              </Show>
                              <Show when={counts().ready > 0}>
                                <span class="ws-count-dot ready">{counts().ready}</span>
                              </Show>
                              <Show when={counts().running > 0}>
                                <span class="ws-count-dot running">{counts().running}</span>
                              </Show>
                            </span>
                          </button>
                          <button
                            type="button"
                            class="repo-popover-dna mono"
                            title={t("Open Harness DNA", "打开 Harness DNA")}
                            onClick={(e) => {
                              e.stopPropagation();
                              setAppStore("ambientPopover", null);
                              openHarnessDnaModal(proj.id);
                            }}
                          >
                            DNA
                          </button>
                        </div>
                      );
                    }}
                  </For>
                  <Show when={appStore.mode === "live"}>
                    <div class="menu-sep" />
                    <button
                      type="button"
                      class="menu-item"
                      onClick={() => {
                        setAppStore("ambientPopover", null);
                        setAppStore("repoModalOpen", true);
                      }}
                    >
                      <span>{t("Manage Folders…", "添加 / 管理目录…")}</span>
                    </button>
                  </Show>
                </div>
              </Show>
            </div>
          </Show>
        </div>

        {/* Right: Minimal High-Frequency Controls */}
        <div class="ambient-header-right">
          <div class="ambient-actions">
            <button
              type="button"
              class="ambient-icon-btn ambient-new-icon"
              disabled={appStore.mode === "live" && appStore.projects.length === 0}
              onClick={() => {
                if (appStore.expandedCardId === null) {
                  requestComposerFocus();
                } else {
                  openQuickDispatch();
                }
              }}
              title={t("New Task (⌘N)", "新建任务 (⌘N)")}
              aria-label={t("New Task", "新建任务")}
            >
              <PhIcon name="plus" size={14.5} />
            </button>

            <Show when={appStore.mode === "live"}>
              <div class="ambient-anchor">
                <button
                  type="button"
                  class={`ambient-policy-chip ${policyBadge().cls} ${policyOpen() ? "open" : ""} ${policyPulse() ? "pulsing" : ""}`}
                  aria-haspopup="menu"
                  aria-expanded={policyOpen()}
                  disabled={policySaving()}
                  onClick={() => {
                    setAppStore("ambientPopover", null);
                    togglePopover("policy");
                  }}
                  title={t("Agent permission policy", "Agent 权限策略")}
                >
                  <Show
                    when={policyBadge().cls === "strict"}
                    fallback={
                      <Show
                        when={policyBadge().cls === "bypass"}
                        fallback={<PhIcon name="shield-check" size={14} />}
                      >
                        <PhIcon name="lightning" size={13.5} />
                      </Show>
                    }
                  >
                    <PhIcon name="shield-warning" size={14} />
                  </Show>
                  <span>{policyBadge().label}</span>
                  <ChevronDown size={11} strokeWidth={2} class="ambient-policy-caret" aria-hidden="true" />
                </button>
                <Show when={policyOpen()}>
                  <div class="ambient-popover policy-popover" role="menu">
                    <div class="menu-label">{t("Permission Policy", "权限策略")}</div>
                    <For each={policyOptions}>
                      {(opt) => {
                        const active = () => currentPolicy() === opt.value;
                        return (
                          <button
                            type="button"
                            role="menuitemradio"
                            aria-checked={active()}
                            class={`policy-option ${opt.value} ${active() ? "active" : ""}`}
                            onClick={() => void selectPolicy(opt.value)}
                          >
                            <span class={`policy-option-icon ${opt.value}`} aria-hidden="true">
                              <Show
                                when={opt.value === "strict"}
                                fallback={
                                  <Show
                                    when={opt.value === "bypass"}
                                    fallback={<PhIcon name="shield-check" size={14.5} />}
                                  >
                                    <PhIcon name="lightning" size={14.5} />
                                  </Show>
                                }
                              >
                                <PhIcon name="shield-warning" size={14.5} />
                              </Show>
                            </span>
                            <span class="policy-option-body">
                              <span class="policy-option-title">{t(opt.labelEn, opt.labelZh)}</span>
                              <span class="policy-option-desc">{t(opt.descEn, opt.descZh)}</span>
                            </span>
                            <Show when={active()}>
                              <Check size={13} strokeWidth={2.4} class="policy-option-check" aria-hidden="true" />
                            </Show>
                          </button>
                        );
                      }}
                    </For>
                  </div>
                </Show>
              </div>
              <button
                type="button"
                class="ambient-icon-btn ambient-clock-btn"
                onClick={() => setAppStore("autopilotsModalOpen", true)}
                title={t("Autopilots (scheduled checks)", "定时巡检")}
                aria-label={t("Autopilots", "定时巡检")}
              >
                <PhIcon name="clock" size={15} />
              </button>
              <button
                type="button"
                class="ambient-icon-btn ambient-settings-btn"
                onClick={() => openSettings()}
                title={t("Settings", "设置")}
                aria-label={t("Settings", "设置")}
              >
                <PhIcon name="gear" size={15} />
              </button>
            </Show>

            <Show when={appStore.mode === "demo"}>
              <div class="ambient-anchor">
                <button
                  type="button"
                  class={`ambient-icon-btn demo-trigger ${appStore.ambientPopover === "demo" ? "active" : ""}`}
                  onClick={() => togglePopover("demo")}
                  title={t("Demo actions & theme", "演示操作与主题")}
                  aria-label="Demo menu"
                >
                  <MoreHorizontal size={15} strokeWidth={2} aria-hidden="true" />
                </button>
                <Show when={appStore.ambientPopover === "demo"}>
                  <div class="ambient-popover demo-popover" role="menu">
                    <div class="menu-label">{t("Demo Triggers", "演示触发")}</div>
                    <button
                      type="button"
                      class="menu-item"
                      onClick={() => {
                        setAppStore("ambientPopover", null);
                        void simulateAlert("blocked_quota");
                      }}
                    >
                      {t("Simulate Quota", "模拟配额超限")}
                    </button>
                    <button
                      type="button"
                      class="menu-item"
                      onClick={() => {
                        setAppStore("ambientPopover", null);
                        void simulateAlert("error");
                      }}
                    >
                      {t("Simulate Error", "模拟执行报错")}
                    </button>
                    <Show when={canSimulateDone()}>
                      {(rt) => (
                        <button
                          type="button"
                          class="menu-item"
                          onClick={() => {
                            setAppStore("ambientPopover", null);
                            void simulateAlert("done", rt().id);
                          }}
                        >
                          {t("Complete Running", "完成运行中任务")}
                        </button>
                      )}
                    </Show>
                    <div class="menu-sep" />
                    <button
                      type="button"
                      class="menu-item"
                      onClick={() => {
                        setAppStore("ambientPopover", null);
                        toggleTheme();
                      }}
                    >
                      <span>{appStore.theme === "carbon" ? t("Light Theme", "浅色主题") : t("Dark Theme", "暗色主题")}</span>
                      <span class="kbd">T</span>
                    </button>
                    <button
                      type="button"
                      class="menu-item"
                      onClick={() => {
                        setAppStore("ambientPopover", null);
                        setLocale(locale() === "zh" ? "en" : "zh");
                      }}
                    >
                      <span>{locale() === "zh" ? "English" : "中文"}</span>
                    </button>
                  </div>
                </Show>
              </div>
            </Show>
          </div>
        </div>
      </header>
    </div>
  );
}

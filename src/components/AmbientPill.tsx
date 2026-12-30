import {
  ChevronDown,
  Clock,
  Moon,
  MoreHorizontal,
  Plus,
  Settings,
  ShieldAlert,
  ShieldCheck,
  Sun,
  Zap,
} from "lucide-solid";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import {
  activeProject,
  appStore,
  decisionTasks,
  isProjectLive,
  openQuickDispatch,
  openSettings,
  pendingPlanCount,
  projectTaskCounts,
  readyTasks,
  runningTasks,
  setActiveProject,
  setAppStore,
  simulateAlert,
  toggleTheme,
} from "../store/appStore";
import { t } from "../i18n";
import { RollingNumber } from "./ui/RollingNumber";

function highlightLane(group: "decision" | "ready" | "running"): void {
  const el = document.querySelector(`.actor-group[data-group="${group}"]`) as HTMLElement | null;
  if (el) {
    el.scrollIntoView({ behavior: "smooth", block: "nearest", inline: "nearest" });
    el.classList.remove("lane-ping");
    void el.offsetWidth;
    el.classList.add("lane-ping");
    window.setTimeout(() => el.classList.remove("lane-ping"), 700);
  }
  setAppStore("ambientPopover", null);
}

export function AmbientPill(props: { onOpenAutopilots?: () => void }) {
  const [bumping, setBumping] = createSignal(false);
  const [thumbStyle, setThumbStyle] = createSignal<{ x: number; w: number; visible: boolean }>({
    x: 0,
    w: 0,
    visible: false,
  });
  let lastTick = appStore.runningPulseTick;
  let headerRef: HTMLElement | undefined;
  let wsTrackRef: HTMLDivElement | undefined;

  const runningCount = () => runningTasks().length;
  const decisionCount = () => decisionTasks().length + pendingPlanCount();
  const readyCount = () => readyTasks().length;

  const syncThumb = () => {
    const track = wsTrackRef;
    if (!track) {
      setThumbStyle((prev) => (prev.visible ? { ...prev, visible: false } : prev));
      return;
    }
    const activeChip = track.querySelector(".ambient-ws-chip.active") as HTMLElement | null;
    if (!activeChip) {
      setThumbStyle((prev) => (prev.visible ? { ...prev, visible: false } : prev));
      return;
    }
    setThumbStyle({
      x: activeChip.offsetLeft,
      w: activeChip.offsetWidth,
      visible: true,
    });
  };

  createEffect(() => {
    void appStore.activeProjectId;
    void appStore.projects.length;
    void appStore.projects.map((p) => p.name).join("|");
    const raf = window.requestAnimationFrame(syncThumb);
    onCleanup(() => window.cancelAnimationFrame(raf));
  });

  createEffect(() => {
    const track = wsTrackRef;
    if (!track || appStore.projects.length === 0 || appStore.projects.length > 3) return;
    const ro = new ResizeObserver(() => syncThumb());
    ro.observe(track);
    window.addEventListener("resize", syncThumb);
    onCleanup(() => {
      ro.disconnect();
      window.removeEventListener("resize", syncThumb);
    });
  });

  createEffect(() => {
    const tick = appStore.runningPulseTick;
    if (tick > lastTick) {
      lastTick = tick;
      setBumping(true);
      const t = window.setTimeout(() => setBumping(false), 480);
      onCleanup(() => window.clearTimeout(t));
    }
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

  const togglePopover = (name: "repo" | "demo") => {
    setAppStore("ambientPopover", (cur) => (cur === name ? null : name));
  };

  const scopeLabel = () => {
    const ap = activeProject();
    if (ap) return ap.name;
    if (appStore.projects.length === 1) return appStore.projects[0].name;
    return "All";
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
      <header class="ambient-header ambient-pill" ref={headerRef} aria-label="Kerb status bar">
        {/* Left: Brand + Workspace Directory Capsules */}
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

          <span class="ambient-sep" aria-hidden="true" />

          <div class="ambient-ws-strip">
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
              <Show
                when={appStore.projects.length <= 3}
                fallback={
                  <div class="ambient-anchor">
                    <button
                      type="button"
                      class={`ambient-repo-btn ${appStore.ambientPopover === "repo" ? "active" : ""}`}
                      onClick={() => togglePopover("repo")}
                      title={activeProject()?.repo_path ?? "Switch workspace"}
                    >
                      <span class={`proj-dot ${scopeLive() ? "live" : ""}`} />
                      <span class="ambient-repo-label">{scopeLabel()}</span>
                      <ChevronDown size={13} strokeWidth={2} class="ambient-caret" />
                    </button>

                    <Show when={appStore.ambientPopover === "repo"}>
                      <div class="ambient-popover repo-popover" role="menu">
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
                        <For each={appStore.projects}>
                          {(proj) => {
                            const counts = () => projectTaskCounts(proj.id);
                            return (
                              <button
                                type="button"
                                class={`menu-item ${appStore.activeProjectId === proj.id ? "selected" : ""}`}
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
                            <span>{t("Manage Folders…", "管理目录…")}</span>
                          </button>
                        </Show>
                      </div>
                    </Show>
                  </div>
                }
              >
                <div class="ws-sliding-track" ref={wsTrackRef}>
                  <span
                    class={`ws-sliding-thumb ${thumbStyle().visible ? "visible" : ""}`}
                    style={{
                      transform: `translateX(${thumbStyle().x}px)`,
                      width: `${thumbStyle().w}px`,
                    }}
                    aria-hidden="true"
                  />
                  <Show when={appStore.projects.length > 1}>
                    <button
                      type="button"
                      class={`ambient-ws-chip ${appStore.activeProjectId === "all" ? "active" : ""}`}
                      onClick={() => setActiveProject("all")}
                    >
                      {t("All", "全部")}
                    </button>
                  </Show>
                  <For each={appStore.projects}>
                    {(proj) => {
                      const counts = () => projectTaskCounts(proj.id);
                      const active = () =>
                        appStore.projects.length === 1 || appStore.activeProjectId === proj.id;
                      return (
                        <button
                          type="button"
                          class={`ambient-ws-chip ${active() ? "active" : ""}`}
                          onClick={() => setActiveProject(proj.id)}
                          title={proj.repo_path}
                        >
                          <span class={`proj-dot ${isProjectLive(proj.id) ? "live" : ""}`} />
                          <span class="ambient-ws-name">{proj.name}</span>
                          <Show when={counts().decision > 0}>
                            <span class="proj-alert-badge">{counts().decision}</span>
                          </Show>
                        </button>
                      );
                    }}
                  </For>
                </div>
              </Show>

              <Show when={appStore.mode === "live"}>
                <button
                  type="button"
                  class="ambient-ws-add-pill"
                  onClick={() => setAppStore("repoModalOpen", true)}
                  title={t("Add or manage workspace folders", "添加或管理工作区目录")}
                >
                  {t("+ Folder", "+ 添加目录")}
                </button>
              </Show>
            </Show>
          </div>
        </div>

        {/* Right: Three-State Counters + Actions */}
        <div class="ambient-header-right">
          <div class="ambient-counters">
            <button
              type="button"
              class={`pill-counter decision ${decisionCount() > 0 ? "has-items" : ""}`}
              onClick={() => highlightLane("decision")}
              title="Jump to Decision group"
            >
              <span class="pill-dot decision" />
              <RollingNumber value={decisionCount()} class="mono" />
              <span class="pill-counter-label">{t("Decision", "待决策")}</span>
            </button>

            <button
              type="button"
              class={`pill-counter ready ${readyCount() > 0 ? "has-items" : ""}`}
              onClick={() => highlightLane("ready")}
              title="Jump to Ready group"
            >
              <span class="pill-dot ready" />
              <RollingNumber value={readyCount()} class="mono" />
              <span class="pill-counter-label">{t("Ready", "待验收")}</span>
            </button>

            <button
              type="button"
              class={`pill-counter running ${runningCount() > 0 ? "has-items" : ""} ${bumping() ? "pill-bump" : ""}`}
              onClick={() => highlightLane("running")}
              title="Jump to Running group"
            >
              <span class={`pill-dot running ${runningCount() > 0 ? "live-breath" : ""}`} />
              <RollingNumber value={runningCount()} class="mono" />
              <span class="pill-counter-label">{t("Running", "运行中")}</span>
            </button>
          </div>

          <span class="ambient-sep" aria-hidden="true" />

          <div class="ambient-actions">
            <button
              type="button"
              class="ambient-new-btn"
              disabled={appStore.mode === "live" && appStore.projects.length === 0}
              onClick={() => openQuickDispatch()}
              title="Dispatch a new task (⌘N / ⌘K)"
            >
              <Plus size={13} strokeWidth={2.2} aria-hidden="true" />
              <span>{t("New", "新建")}</span>
              <span class="kbd">⌘N</span>
            </button>

            <button
              type="button"
              class="ambient-icon-btn ambient-theme-icon"
              onClick={toggleTheme}
              title={`Switch to ${appStore.theme === "paper" ? "dark" : "light"} theme (T)`}
              aria-label="Switch theme"
            >
              <Show
                when={appStore.theme === "paper"}
                fallback={<Sun size={14} strokeWidth={1.9} aria-hidden="true" />}
              >
                <Moon size={14} strokeWidth={1.9} aria-hidden="true" />
              </Show>
            </button>

            <Show when={appStore.mode === "live"}>
              <button
                type="button"
                class={`ambient-policy-chip ${policyBadge().cls}`}
                onClick={() => openSettings("general")}
                title="Agent permission policy"
              >
                <Show
                  when={policyBadge().cls === "strict"}
                  fallback={
                    <Show
                      when={policyBadge().cls === "bypass"}
                      fallback={<ShieldCheck size={12.5} strokeWidth={2} aria-hidden="true" />}
                    >
                      <Zap size={12} strokeWidth={2.1} aria-hidden="true" />
                    </Show>
                  }
                >
                  <ShieldAlert size={12.5} strokeWidth={2} aria-hidden="true" />
                </Show>
                <span>{policyBadge().label}</span>
              </button>
              <button
                type="button"
                class="ambient-icon-btn"
                onClick={() => props.onOpenAutopilots?.()}
                title={t("Autopilots (scheduled checks)", "定时巡检")}
                aria-label={t("Autopilots", "定时巡检")}
              >
                <Clock size={14} strokeWidth={1.9} aria-hidden="true" />
              </button>
              <button
                type="button"
                class="ambient-icon-btn"
                onClick={() => openSettings("general")}
                title={t("Settings", "设置")}
                aria-label={t("Settings", "设置")}
              >
                <Settings size={14} strokeWidth={1.9} aria-hidden="true" />
              </button>
            </Show>

            <Show when={appStore.mode === "demo"}>
              <div class="ambient-anchor">
                <button
                  type="button"
                  class={`ambient-icon-btn demo-trigger ${appStore.ambientPopover === "demo" ? "active" : ""}`}
                  onClick={() => togglePopover("demo")}
                  title="Demo actions & theme"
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

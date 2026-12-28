import { createEffect, createSignal, For, Show } from "solid-js";
import {
  appStore,
  dispatchNewTask,
  prefillCoordinatorComposer,
  projectName,
  selectCoordinator,
  selectTask,
  setActiveProject,
  setAppStore,
  simulateAlert,
  toggleTheme,
  visibleTasks,
} from "../store/appStore";
import { formatMB } from "../types/protocol";

interface PaletteCmd {
  label: string;
  hint: string;
  run: () => void | Promise<void>;
}

export function CommandPalette() {
  const [query, setQuery] = createSignal("");
  const [selectedIdx, setSelectedIdx] = createSignal(0);
  let inputRef: HTMLInputElement | undefined;

  createEffect(() => {
    if (appStore.paletteOpen) {
      setQuery("");
      setSelectedIdx(0);
      queueMicrotask(() => inputRef?.focus());
    }
  });

  const commands = (): PaletteCmd[] => {
    const projectSwitchCmds: PaletteCmd[] = [
      {
        label: `切换视图：ALL 全部项目 (${appStore.projects.length})`,
        hint: "ALL",
        run: () => setActiveProject("all"),
      },
      ...appStore.projects.map((p) => ({
        label: `聚焦项目：${p.name} (${p.default_branch})`,
        hint: "PROJ",
        run: () => setActiveProject(p.id),
      })),
    ];

    const base: PaletteCmd[] = [
      {
        label: "添加 / 管理本地 Git 仓库 (+ 项目)",
        hint: "REPO",
        run: () => setAppStore("repoModalOpen", true),
      },
      ...projectSwitchCmds,
      {
        label: "全局设置 & 主控指令 (模型 / 配额 / opencode 路径)",
        hint: "CONF",
        run: () => setAppStore("settingsModalOpen", true),
      },
      {
        label: "主控查进度 (汇总当前视图并行任务)",
        hint: "STAT",
        run: () => {
          selectCoordinator();
          return dispatchNewTask("查进度");
        },
      },
      {
        label: "切换主题 (CARBON / PAPER)",
        hint: "T",
        run: toggleTheme,
      },
      {
        label: "切回主控对话 Bot (异步派发任务)",
        hint: "0",
        run: selectCoordinator,
      },
      {
        label: "模板：/bug 修 Bug（512MB · 5min · 必补回归单测）",
        hint: "TPL",
        run: () => prefillCoordinatorComposer("/bug "),
      },
      {
        label: "模板：/feat 写功能（1GB · 10min · 遵循模块边界）",
        hint: "TPL",
        run: () => prefillCoordinatorComposer("/feat "),
      },
      {
        label: "模板：/refactor 重构（行为等价 · 分步 Checkpoint）",
        hint: "TPL",
        run: () => prefillCoordinatorComposer("/refactor "),
      },
      {
        label: "模板：/test 补单测（512MB · 5min · 仅改测试文件）",
        hint: "TPL",
        run: () => prefillCoordinatorComposer("/test "),
      },
      {
        label: "规划：/plan 智能拆解复合需求（输出 Plan Preview Card）",
        hint: "PLAN",
        run: () => prefillCoordinatorComposer("/plan "),
      },
      {
        label: "模拟一条 BLOCKED / QUOTA 告警 Toast",
        hint: "SIM",
        run: () => simulateAlert("blocked_quota"),
      },
      {
        label: "模拟一条 FAILED / ERROR 熔断告警",
        hint: "SIM",
        run: () => simulateAlert("error"),
      },
      {
        label: "模拟一条 CHECKPOINT 快照事件",
        hint: "SIM",
        run: () => simulateAlert("checkpoint"),
      },
      ...visibleTasks().map((t) => ({
        label:
          appStore.projects.length > 1
            ? `[${projectName(t.project_id)} · ${t.state.toUpperCase()}] ${t.title}`
            : `[${t.state.toUpperCase()}] ${t.title}`,
        hint: formatMB(t.disk_usage_bytes),
        run: () => selectTask(t.id),
      })),
    ];
    const q = query().trim().toLowerCase();
    return q ? base.filter((c) => c.label.toLowerCase().includes(q)) : base;
  };

  const execute = (idx: number) => {
    const list = commands();
    const target = list[idx];
    if (!target) return;
    setAppStore("paletteOpen", false);
    void target.run();
  };

  return (
    <Show when={appStore.paletteOpen}>
      <div
        class="palette-backdrop"
        onClick={(e) => {
          if (e.target === e.currentTarget) setAppStore("paletteOpen", false);
        }}
      >
        <div class="palette">
          <input
            ref={inputRef}
            type="text"
            value={query()}
            onInput={(e) => {
              setQuery(e.currentTarget.value);
              setSelectedIdx(0);
            }}
            onKeyDown={(e) => {
              const list = commands();
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setSelectedIdx((i) => (i + 1) % Math.max(1, list.length));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setSelectedIdx(
                  (i) => (i - 1 + Math.max(1, list.length)) % Math.max(1, list.length),
                );
              } else if (e.key === "Enter") {
                e.preventDefault();
                execute(selectedIdx());
              }
            }}
            placeholder="> 输入命令、项目名或任务名... (↑↓ 选择 · ↵ 执行 · ESC 退出)"
          />
          <div class="palette-list">
            <For each={commands()}>
              {(cmd, idx) => (
                <div
                  class={`palette-item ${idx() === selectedIdx() ? "selected" : ""}`}
                  onClick={() => execute(idx())}
                >
                  <span>{cmd.label}</span>
                  <span style={{ opacity: "0.7" }}>{cmd.hint}</span>
                </div>
              )}
            </For>
          </div>
        </div>
      </div>
    </Show>
  );
}

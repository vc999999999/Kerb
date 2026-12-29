import { createEffect, createSignal, For, Show } from "solid-js";
import {
  appStore,
  openNewConversation,
  projectName,
  selectTask,
  setActiveProject,
  setAppStore,
  showActionError,
  simulateAlert,
  toggleTheme,
  visibleTasks,
} from "../store/appStore";

interface PaletteCmd {
  label: string;
  hint: string;
  category: "LIVE" | "SIM" | "COMMON";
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
    const projectSwitchCmds: PaletteCmd[] =
      appStore.projects.length > 1
        ? [
            {
              label: `查看全部仓库 (${appStore.projects.length})`,
              hint: "筛选",
              category: "COMMON",
              run: () => setActiveProject("all"),
            },
            ...appStore.projects.map((p) => ({
              label: `仅看仓库：${p.name}`,
              hint: p.default_branch,
              category: "COMMON" as const,
              run: () => setActiveProject(p.id),
            })),
          ]
        : [];

    const base: PaletteCmd[] = [
      {
        label: "开启新会话",
        hint: "⌘N",
        category: "COMMON",
        run: () => openNewConversation(),
      },
      {
        label: "先拆解复杂需求（Task Plan）",
        hint: "/plan",
        category: "COMMON",
        run: () => openNewConversation({ planMode: true }),
      },
      {
        label: "模板：修 Bug",
        hint: "/bug",
        category: "COMMON",
        run: () => openNewConversation({ template: "bug" }),
      },
      {
        label: "模板：写功能",
        hint: "/feat",
        category: "COMMON",
        run: () => openNewConversation({ template: "feat" }),
      },
      {
        label: "模板：重构",
        hint: "/refactor",
        category: "COMMON",
        run: () => openNewConversation({ template: "refactor" }),
      },
      {
        label: "模板：补单测",
        hint: "/test",
        category: "COMMON",
        run: () => openNewConversation({ template: "test" }),
      },
      {
        label: "管理本地 Git 仓库",
        hint: "仓库",
        category: "LIVE",
        run: () => setAppStore("repoModalOpen", true),
      },
      {
        label: "打开设置（CLI、配额、安全、维护）",
        hint: "设置",
        category: "LIVE",
        run: () => setAppStore("settingsModalOpen", true),
      },
      {
        label:
          appStore.theme === "carbon"
            ? "切换为浅色外观 (Paseo Light)"
            : "切换为深色外观 (Paseo Dark)",
        hint: "T",
        category: "COMMON",
        run: toggleTheme,
      },
      ...projectSwitchCmds,
      {
        label: "模拟一条配额超限告警",
        hint: "演示",
        category: "SIM",
        run: () => simulateAlert("blocked_quota"),
      },
      {
        label: "模拟一条执行报错熔断",
        hint: "演示",
        category: "SIM",
        run: () => simulateAlert("error"),
      },
      {
        label: "模拟一条快照节点",
        hint: "演示",
        category: "SIM",
        run: () => simulateAlert("checkpoint"),
      },
      ...visibleTasks().map((t) => ({
        label:
          appStore.projects.length > 1
            ? `${projectName(t.project_id)} · ${t.title}`
            : t.title,
        hint:
          t.state === "done"
            ? "待验收"
            : t.state === "blocked"
              ? "需要你"
              : t.state === "failed"
                ? "失败"
                : "运行中",
        category: "COMMON" as const,
        run: () => selectTask(t.id),
      })),
    ];

    const q = query().trim().toLowerCase();
    return base.filter((c) => {
      if (appStore.mode === "demo" && c.category === "LIVE") return false;
      if (appStore.mode === "live" && c.category === "SIM") return false;
      return !q || c.label.toLowerCase().includes(q) || c.hint.toLowerCase().includes(q);
    });
  };

  const execute = (idx: number) => {
    const list = commands();
    const target = list[idx];
    if (!target) return;
    setAppStore("paletteOpen", false);
    void Promise.resolve(target.run()).catch(showActionError);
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
            placeholder="搜索命令、模板或线程..."
          />
          <div class="palette-list">
            <For each={commands()}>
              {(cmd, idx) => (
                <div
                  class={`palette-item ${idx() === selectedIdx() ? "selected" : ""}`}
                  onClick={() => execute(idx())}
                >
                  <span>{cmd.label}</span>
                  <span style={{ color: "var(--text-muted)", "font-size": "11.5px" }}>
                    {cmd.hint}
                  </span>
                </div>
              )}
            </For>
          </div>
        </div>
      </div>
    </Show>
  );
}

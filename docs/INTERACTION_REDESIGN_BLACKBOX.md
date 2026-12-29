# Kerb 交互重构方案：完全黑匣子注意力控制台（Black-Box Focus Deck）

> 文档状态：设计定稿（可直接指导前端重构）  
> 目标版本：Kerb v0.2（UI 范式重写，Rust Harness 后端零大改）  
> 核心定位：**零列表 · 零过程 · 零历史**——只保留「静默状态胶囊」与「按需通知卡堆」。

---

## 1. 为什么要推翻“左列表 + 右对话”

Kerb v0.1 虽然在后端做完了极硬的 Harness 底座（Git Worktree 隔离、SQLite `append-only` 事件流、Shadow Checkpoint、Vault Guard、Quota-as-Attention），但前端交互仍然沿用了 **Slack / ChatGPT 时代的“左侧会话列表 + 右侧对话流”**：

- **左列表制造巡检焦虑**：哪怕按状态分了 3 组，用户依然被迫去扫视、点选、记忆每个线程的上下文。
- **过程流是伪安全感**：Agent 读文件、搜代码、修编译报错的过程，本质上等同于推理模型的 **隐式思维链（Implicit Reasoning）**。用户盯着过程看，只是在用肉眼充当防火墙；既然 Kerb 后端已经有硬护栏，前端就不该再把过程摆到台前。
- **历史记录是注意力垃圾**：一个任务合并进主分支或被丢弃后，99% 的对话过程永远不会再被阅读，留在列表里只会不断稀释主屏信噪比。

### 新范式三条铁律
1. **零列表（No Sidebar / No Inbox）**：彻底移除左侧任务列表与归档列表，用户永远不做“去列表中找任务”的动作。
2. **零过程（Black-Box Execution）**：执行中的 Agent 完全黑盒化，不展示对话气泡、不展示工具调用流、不展示实时终端输出。
3. **零历史（Ephemeral Surface）**：卡片一经处理（批准/合并/丢弃），立刻从界面彻底退场，目标永远是 **Queue Zero（清零）**。

> **安全边界说明**：UI 层的“完全黑匣子”不等于后端丢弃数据。Rust 端的 SQLite `append-only` 事件流、大日志 Blob 与 `refs/kerb/checkpoints/...` Shadow Checkpoint **照常全量落盘**，作为底层可回滚与事故排查的“飞机黑匣子”，只是默认绝不暴露在日常交互界面中。

---

## 2. 全新信息架构：2 个核心表面 + 2 个按需浮层

整个应用从“1280×820 重型多栏 IDE 壳子”坍缩为一套极简、可随时隐身的注意力表面：

```text
┌──────────────────────────────────────────────────────────┐
│  [ 表面 A ] 顶部静默状态胶囊（Ambient Status Pill）         │
│  kerb · ● 4 Running · ● 1 Decision · ● 2 Ready · [⌘N]    │
└──────────────────────────────────────────────────────────┘

                ┌────────────────────────────────────┐
                │  [ 表面 B ] 中央单卡堆（Focus Deck）  │
                │  同一时刻屏幕永远只展示 1 张焦点卡      │
                │  背后压着最多 2 张待处理卡片边缘       │
                └────────────────────────────────────┘
                  └──────────────────────────────┘
                    └──────────────────────────┘

  按需浮层 1：⌘N 居中极速派发器（Quick Dispatch）— 发完即关，不进对话页
  按需浮层 2：Space 全屏 Diff 抽屉（Diff Drawer）— 仅在验收需要细审或批注时展开
```

### 2.1 表面 A：静默状态胶囊（Ambient Status Pill）
替代现有的 `TopBar.tsx` + `Sidebar.tsx`。
- **视觉形态**：屏幕顶部居中的细长半透明胶囊（未来在 Phase 2 可直接变为 macOS 顶部菜单栏 Tray / 悬浮 HUD）。
- **信息元素（克制到极致）**：
  1. **仓库作用域切换**：当前仅 1 个仓库时直接显示仓库名；多仓库时点击弹出极简下拉，不占横向空间。
  2. **三色状态计数**：
     - `● N Running`（静默绿，无红点、无跳动）
     - `● N Decision`（琥珀黄，`N > 0` 时常亮）
     - `● N Ready`（冷蓝，`N > 0` 时常亮）
  3. **两个动作图标**：`⌘N`（派发新任务）、`⚙`（全局设置 / 仓库配置）。
- **Running 仅提供“心跳窥视”，绝不进聊天**：
  - 点击或悬停 `● 4 Running` 时，下拉一个极简只读浮层，每行仅显示：`任务标题` + `当前阶段词（如 Editing / Testing）` + `已耗时` + `占盘` + 一个 `[中止]` 按钮。
  - **不可点击进入详情页**，彻底切断“忍不住点进去监工”的诱惑。

### 2.2 表面 B：中央单卡堆（Unified Focus Deck）
升级现有 `AgentAskDeck.tsx`，成为整个应用的**唯一主舞台**。
- **队列排序规则（严格按紧迫度）**：
  1. **P0 — 拍板卡**：`state ∈ {blocked, failed}`（权限拦截、配额超限、合并冲突、连续报错熔断）。
  2. **P1 — 方向闸门卡**：`plan_proposed` 且未确认（仅当用户用 `/plan` 派发复杂任务时出现）。
  3. **P2 — 验收卡**：`state === "done"`（任务已完成，等待审阅结果并合并回收）。
- **清零态（Queue Zero）**：
  - 当所有需要人类处理的卡片都清完后，主舞台彻底清空，只留居中一行平静提示：
    - 若后台有任务：`4 个任务正在黑匣子中静默执行 · 按 ⌘N 派发新任务 · Esc 隐藏到状态栏`
    - 若全部空闲：`全部清零 · 按 ⌘N 开始新任务`

### 2.3 按需浮层 1：极速派发器（Quick Dispatch Modal）
复用 `AiComposer.tsx` 的输入与模板能力，改为 **Raycast / Spotlight 风格居中浮层**：
- 按 `⌘N` 或 `⌘K` 呼出。
- 支持输入自然语言需求、多行批量并发派发、模板前缀（`/bug` `/feat` `/refactor` `/test` `/plan`）。
- **关键交互变更**：按下 `Enter` 发送后，**浮层立刻关闭**，胶囊上的 `Running` 数字 `+1`（附带极轻的飞入微动效），**绝不跳转到任何“新对话页面”**。

### 2.4 按需浮层 2：Diff 审阅抽屉（Diff Inspector）
直接复用现有 `DiffDrawer.tsx` + `InlineDiffView.tsx`，仅在以下时机出现：
- 在**验收卡**按 `Space` 或 `D` 时展开，审阅完整代码改动。
- 支持行内批注；点击「打包打回」后，抽屉关闭，任务状态切回 `reviewing / running`，**当前验收卡直接飞出队列重新潜入黑匣子**，改完后再吐出一张新的验收卡。

---

## 3. 三类通知卡详细设计（对齐 `src/types/protocol.ts`）

### 3.1 拍板卡（Decision / Quota / Error Card）
数据来源：`Task` (`blocked` | `failed`) + 最新未解决的 `DecisionRequiredPayload` / `conflict_detected`。

- **顶部元信息**：琥珀色标签（如 `NEED DECISION · VAULT GUARD` / `QUOTA` / `CONFLICT`）+ 右侧单行 `branch_name` 与 `disk_usage / quota_limit`。
- **主标题**：一句话点出要拍板的事（如 `允许扩容 Worktree 磁盘配额？` / `检测到高危命令 rm -rf，是否放行？`）。
- **摘要区**：≤ 3 句人话说明现状与风险，不展示原始日志。
- **精简现场（可选，≤ 5 行）**：仅展示触发拦截的那条命令、冲突文件列表或最后一条报错摘要（来自 `context_preview`）。
- **底部动作条**：
  - 直接渲染 `DecisionRequiredPayload.actions`，每个按钮带快捷键角标（如 `[Y] 允许一次` / `[E] 本任务放行` / `[C] 清理缓存` / `[R] 换方案` / `[X] 终止并清理`）。
  - 底部保留一行极简补充输入框（`补充一句指令直接打回…`），回车发送后卡片立刻退场。

### 3.2 方向确认卡（Plan Gate Card，可选防跑偏闸门）
数据来源：`PlanPreviewPayload`（仅在 `/plan` 模式触发）。

- **定位**：解决“完全黑匣子最怕一开始理解跑偏，闷头白干 10 分钟”的唯一风险点。
- **内容**：列出拆解后的子任务标题、预计改动路径范围（`scope_hint`）、潜在冲突提示（`conflict_notes`）。
- **动作条**：`[Y] 确认并发射进黑匣子` / `[E] 修改拆解` / `[Esc] 取消`。按下 `Y` 后，卡片消失，胶囊 `Running` 计数直接增加。

### 3.3 验收卡（Acceptance Card）
数据来源：`Task` (`done`) + `AcceptanceReadyPayload`。

- **顶部元信息**：冷蓝色标签 `READY TO ACCEPT` + 分支名 + 测试状态徽标（`Tests Passed` / `Tests Failed` / `No Tests`）+ 实际占盘（如 `+42 MB`）。
- **主标题**：任务标题。
- **变更总结**：3 句以内人话总结“改了什么、为什么这么改、有没有风险”（来自 `summary`）。
- **改动文件清单**：紧凑列表展示 `changed_files`（文件名 + `+added / -deleted`），默认最多显示 5 个文件，超出折叠为 `+N more files`。
- **核心 Diff 预览**：直接内嵌最多 6～8 行最具代表性的高亮 Diff（或点击 `Space` 展开完整 `DiffDrawer`）。
- **经验沉淀单行勾选（可选）**：若存在 `experience_suggestion`，以一行可勾选小条呈现（`☑ 记住这条经验：...`），随合并一并写入，不单独弹窗打扰。
- **底部动作条**：
  - `[M] 合并回主分支并回收 Worktree`（主按钮，执行现有 5 条件安全合并）
  - `[Space] 查看完整 Diff / 行内批注打回`
  - `[B] 回退到上一 Checkpoint`
  - `[X] 丢弃改动并彻底清理`
  - `⋯`（冷逃生口，仅在极端情况使用：`在外部编辑器打开 Worktree` / `导出底层黑匣子事件 JSON`）

---

## 4. 键盘优先操作流（Zero-Mouse Workflow）

整个控制台按“清零队列”节奏设计，双手不离键盘即可完成全部闭环：

| 快捷键 | 生效范围 | 行为 |
| :--- | :--- | :--- |
| `⌘N` / `⌘K` | 全局 | 唤起居中「极速派发器」，回车发射并自动关闭 |
| `Y` / `C` / `R` / `N` | 前景为拍板卡 / Plan 卡 | 直接触发对应动作，卡片退场并自动翻出下一张 |
| `M` | 前景为验收卡 | 执行 5 条件安全合并与 Worktree 回收，卡片退场 |
| `Space` 或 `D` | 前景为验收卡 | 打开/关闭全屏 `DiffDrawer`（支持行内批注打回） |
| `B` | 前景为验收卡 / 拍板卡 | 唤起轻量化 Checkpoint 选择并一键回退 |
| `X` | 前景任意卡 | 二次确认后丢弃任务并回收 Worktree |
| `Tab` / `Shift+Tab` | 队列 ≥ 2 张卡 | 将当前卡暂时推到队尾，切下一张处理 |
| `Esc` | 全局 | 逐层关闭浮层（批注 → 抽屉 → 派发器 → 设置）；无浮层时在 Phase 2 隐藏窗口至菜单栏 |
| `T` | 全局（非输入态） | 切换深色/浅色主题 |

---

## 5. 基于现有代码库的改造映射表

由于 Kerb 的后端 IPC（`src-tauri/src/commands/`）与前端 Store（`src/store/appStore.ts`）已经完全事件驱动，本次改造 **90% 集中在 `src/components/` 和样式层**：

### 5.1 彻底移除 / 下线的组件
| 现有文件 | 处理方式 | 原因 |
| :--- | :--- | :--- |
| `src/components/Sidebar.tsx` | **移除** | 废除左侧任务列表、状态分组和归档历史入口 |
| `src/components/MainCanvas.tsx` (62KB) | **移除 / 拆解** | 废除长对话线程流、历史消息渲染、过程卡片流 |
| `src/components/cards/ToolBatchBar.tsx` | **下线（不再渲染）** | 黑匣子模式下主界面不再展示任何工具调用过程条 |
| `src/components/cards/CheckpointCard.tsx` | **收编为弹窗/动作** | 不再作为对话流卡片穿插，仅在验收卡按 `B` 时按需列出回滚锚点 |

### 5.2 升级重构的组件
| 现有文件 | 改造目标 | 关键改动 |
| :--- | :--- | :--- |
| `src/components/TopBar.tsx` | 重构为 `AmbientPill.tsx` | 改为居中悬浮胶囊形态；内置 `Running / Decision / Ready` 计数与 Running 只读心跳下拉 |
| `src/components/AgentAskDeck.tsx` | 升级为 `FocusDeck.tsx` | 从“仅处理 `blocked/failed`”扩展为统一调度 `Decision` + `Plan` + `Acceptance` 三类卡片；移除“进入线程 →”按钮；加入卡堆翻页与 `Queue Zero` 空态 |
| `src/components/AiComposer.tsx` | 封装为 `QuickDispatchModal.tsx` | 改为 `⌘N` 呼出的居中模态框，发送成功后自动关闭并保持停留在 Focus Deck |
| `src/components/PlanMorphCard.tsx` | 适配为 `FocusDeck` 内嵌卡 | 统一卡片尺寸与键盘操作（`Y` 确认并发射） |
| `src/App.tsx` | 精简主壳子 | 删除 `.workspace` 两栏结构，改为 `<AmbientPill /> + <FocusDeck />`；重构全局快捷键以对齐上表 |
| `src/store/appStore.ts` | 新增队列派生选择器 | 新增 `focusQueue()` 计算属性（按 `P0 > P1 > P2` 排序）；移除 `activeId` 强依赖线程视图的逻辑；新增 `skipCardToBack(taskId)` |

### 5.3 直接复用（几乎零改动）
- `src/components/DiffDrawer.tsx` & `src/components/InlineDiffView.tsx`
- `src/components/SettingsModal.tsx` & `src/components/RepoConfigModal.tsx`
- `src/components/ToastStack.tsx`
- `src-tauri/` 全部核心模块（`adapters`、`worktree`、`quota`、`security`、`store`、`event_hub`）

---

## 6. 分阶段落地路线

### Phase 1：前端黑匣子 MVP（1～2 天，纯前端改造）
1. 在 `appStore.ts` 实现 `focusQueue()` 统一队列与 `skipCardToBack()`。
2. 编写 `AmbientPill.tsx`、`FocusDeck.tsx`（含拍板卡、Plan 卡、验收卡、Queue Zero 空态）与 `QuickDispatchModal.tsx`。
3. 改造 `App.tsx`，移除 `Sidebar` 与 `MainCanvas` 线程视图，跑通全键盘闭环（`⌘N` 派发 → 黑匣子执行 → `Y` 拍板 → `Space` 审 Diff / 批注打回 → `M` 合并消失）。
4. 更新 `tests/ui_e2e.py` 以覆盖新的无列表 Focus Deck 流程。

### Phase 2：真正“隐身”的桌面体验（macOS 原生增强）
1. **接入 Tauri Tray（系统菜单栏图标 + 实时计数）**：`Running` 时主窗口可完全隐藏（`Esc` 退入菜单栏），菜单栏直接显示 `Kerb · 1!`。
2. **全局快捷键唤起（`tauri-plugin-global-shortcut`）**：在任意编辑器或浏览器中按全局热键，瞬间浮出 Focus Deck 或极速派发器，处理完自动隐藏。
3. **精简窗口尺寸**：调整 `src-tauri/tauri.conf.json` 默认窗口为更紧凑、适合居中单卡的比例（如 `880 × 640`，无多余空白边框）。

### Phase 3：补齐黑匣子的灵魂——真模型 3 句跃迁摘要器
- 黑匣子模式下，**用户只看总结不看过程**，因此总结质量直接决定信任度。
- 将 `src-tauri/src/coordinator/` 中当前的“确定性规则摘要器”升级为可配置轻量在线/本地 LLM 摘要（仅在 `Running → Blocked` 和 `Running → Done` 两个跃迁点触发一次，输入为 Git Diff Stat + 关键变更 + 测试输出，严格约束输出 ≤ 3 句、≤ 120 字），失败时自动降级回现有确定性摘要器。

---

## 7. 验收标准（如何判断这次重构成功了）

- **5 秒拍板率**：绝大多数拍板卡和验收卡不需要打开任何额外日志，扫一眼卡片即可在 5 秒内按下 `Y` 或 `M`。
- **零巡检负担**：同时并行 4 个任务时，屏幕无任何滚动输出、无任何列表红点焦虑。
- **真正敢不看过程**：连续自用 7 天真实开发任务，打开冷逃生口（导出原始日志）的次数低于总任务数的 10%。

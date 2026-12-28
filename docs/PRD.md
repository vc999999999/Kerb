# Kerb 完整产品设计文档（PRD）

> **版本**：v1.0（MVP 定稿）
> **更新日期**：2026-12-28
> **关联文档**：初版设计总结 [`ade.md`](../ade.md) · 参考项目索引 [`refs/README.md`](../refs/README.md)

---

## 1. 产品定位、核心原则与边界

### 1.1 产品定位
**Kerb** 是面向个人的**本地优先（Local-first）注意力控制台（Personal ADE）**，聚焦单机多任务并行场景下的三个核心问题：**保护人类注意力、管住执行状态、守住本机资源边界**。

### 1.2 核心哲学：“不造外设轮子，死磕 Harness 控制面”
- **直接复用成熟方案**：底层 Coding Agent（首接 **OpenCode / ACP 通用协议**）、Shiki 代码高亮、Markdown 渲染、Diff 视图组件、Git Worktree 原生能力。
- **亲手打磨核心层**：确定性状态机、SQLite `append-only` 事件总线、注意力漏斗、任务级 Checkpoint、资源配额熔断（Quota-as-Attention）、以及验收卡行内 Diff 批注打回闭环。

### 1.3 明确不做（Non-Goals / MVP 及近期红线）
- 不做账号系统、云端同步、团队协作或他人围观。
- 不做跨设备 Harness 状态同步（多机异步开发交给 GitHub）。
- 不做拟人化的“产品 / 架构 / 前端 / 后端”多岗位分工 Bot（避免交接损耗和上下文撕裂）。
- 不内置终端复用器（PTY 分屏）、内置 Chromium 浏览器或 Computer-Use 重外设。
- 不自建 LLM Runtime 与多供应商计费网关（模型与 Key **全局统一配置**，或直接沿用已登录 CLI 的配置）。

---

## 2. 核心概念与异步主控模型

### 2.1 三层分工架构

| 层级 | 核心职责 | 实现方式 |
| :--- | :--- | :--- |
| **执行层（Task Worker）** | 读代码、改文件、跑命令、单任务内自修 | 后台托管无头 **OpenCode / ACP 协议** 子进程，与 **Git Worktree 1:1 绑定**，一口气干完一个独立任务。 |
| **控制与状态层（Harness 内核）** | 管秩序、守底线、存状态 | Rust 确定性代码驱动：Worktree 生命周期、SQLite `append-only` 事件流、Shadow Checkpoint、状态机流转、软配额监控与熔断。 |
| **调度与注意力层（主控对话 Bot）** | 承接用户自然语言指令、异步拆解派发、关键跃迁汇报 | **非阻塞的对话入口**，同时在状态跃迁（`Blocked / Failed / Done`）时生成 3 句以内人话摘要、拍板卡或验收卡。 |

### 2.2 关键澄清：主控 Bot 不会串行卡住开发进度
针对“单项目一个主控会不会限制并行开发”的设计约束，Kerb 明确采用**“异步派发 + 全局统一模型配置”**：
1. **一个项目（Repo）对应一个常驻主控对话入口**：你可以持续和它聊新需求、改方向、查进度，**它本身不阻塞任何正在后台跑的 Worktree 任务**。
2. **职责是“调度器”，不是“串行工人”**：聊清楚一个需求后，主控 Bot 立即派发一个独立 Task（自动创建 Git Worktree + 独立 ACP 会话），后台并行执行；你紧接着可以继续让它派发第 2、第 3 个功能。
3. **角色可自定义，模型全局统一**：
   - 不写死固定的“总管人设”——主控 Bot 的拆解风格、汇报习惯和工作约束完全由你在交流或项目配置中自定义（存为可编辑指令）。
   - **模型配置全局统一**，不再给每个 Bot 或任务维护一套繁琐的独立模型路由（仅在未来确有需要时作为高级覆盖项开放）。
4. **汇报纪律**：主控 Bot 平时**静默隐身**（绝不播报“好的，我正在读取文件”）；只在 `Blocked`、`Failed`、`Done` 或配额触发时输出 **5 秒可读**的结构化卡片。

---

## 3. 确定性状态机与生命周期

综合借鉴 **Herdr**（`done` 与 `idle` 分离）和 **Rex OSC 7501**（免心跳 + 完成态保留），每个 Task 遵循以下严格状态机：

| 状态 | 含义 | 左侧栏分组 | 生命周期规则 |
| :--- | :--- | :--- | :--- |
| `queued` | 已创建 Worktree，等待启动执行 | 正在后台跑（静音） | 启动进程后进入 `running`。 |
| `running` | 子进程执行中（可选带阶段名/进度） | 正在后台跑（静音折叠） | 进程退出或收到终态事件时离开此态；**免心跳**。 |
| `blocked` | 卡住等待人类拍板（附 `kind: permission \| question \| quota`） | **需要你拍板 / 报错（置顶高亮）** | 用户提交决策并恢复执行后回到 `running`。 |
| `failed` | 执行报错、连续失败或超时熔断停止 | **需要你拍板 / 报错（置顶高亮）** | **即使子进程已退出仍保留**，直到用户重试或归档。 |
| `done` | 已完成待验收（**用户尚未审阅确认**） | **已完成待验收（集中审阅）** | **即使子进程已退出仍保留**，直到用户查看确认或合并。 |
| `reviewing` | 用户在验收卡批注了行内 Diff 并打回修改 | 正在后台跑（静音） | 打回意见注入原 Worktree 会话，重新进入 `running`。 |
| `merged` | 已合并回主分支，触发安全回收 | 历史归档（默认隐藏） | 满足 5 条件安全检查后自动清理 Worktree 目录。 |
| `archived` | 用户主动放弃 / 取消并清理 | 历史归档（默认隐藏） | 同上，保留事件流与摘要供回溯。 |

> **核心语义细节（防漏单）**：`done`（跑完还没看过）与 `merged / archived`（已处理）严格区分；任务完成后只要用户没验收，它就会稳稳待在“已完成待验收”分组里，不会因为子进程退出而消失。

---

## 4. 极简 2 栏交互与卡片流规范

### 4.1 首屏布局：极简 2 栏 + 抽屉/弹窗
- **左侧任务栏（固定宽度，按状态机强分 3 组，而非按时间倒序）**：
  1. **需要你拍板 / 报错（置顶高亮）**：`blocked` / `failed`，显示原因类型图标（权限 / 提问 / 配额 / 报错）。
  2. **正在后台跑（静音折叠）**：`running` / `queued` / `reviewing`，默认仅显示任务名与当前阶段，**不跳红点、不抢焦点**。
  3. **已完成待验收（集中审阅）**：`done`，显示改动文件数、测试状态与实际占盘大小。
  - 底部提供常驻入口切换回 **主控对话 Bot**（创建/拆解任务、查看全局状态）。
- **右侧主画布（卡片流）**：
  - 点击任意任务或主控 Bot 立即切换，**历史卡片、Checkpoint、事件记录全部从 SQLite 秒开，零等待**。
  - **Diff、文件改动列表、完整文件预览**：点击卡片上的按钮后以**右侧抽屉或大弹窗**打开，不常驻占据第 3 栏空间，保证主阅读区清爽。
- **浏览与控制解耦**：暂停、重试、中止、强制清理 Worktree 等重操作统一放在顶栏或验收卡，不混入对话流打断阅读。

### 4.2 卡片流：过程噪音与决策信号物理隔离
- **低噪底噪（默认折叠）**：读文件、搜代码、常规命令输出自动聚合成一行细灰条（如 `▶ 已执行 8 次工具调用 · 耗时 14s`），按需点击展开查看原文。
- **高噪信号（常驻展开 + 可直接操作）**：仅保留 3 种核心卡片：

#### (1) 拍板卡（Decision Card）
触发场景：Agent 请求权限/确认、方案分歧提问、连续报错卡死、**软配额超限申请扩容**。
- **字段**：`task_id`、`kind`（`permission | question | quota | error`）、`summary`（1~2 句人话说明为什么停下）、`context_preview`（关键命令/路径/报错片段）、`actions`（操作按钮数组，如 `允许本次` / `拒绝` / `批准 +1GB` / `清理旧缓存` / `换方案`）。

#### (2) Checkpoint 卡
触发场景：任务关键节点（如开始改动前、每轮修改完成、打回重改前）自动生成轻量代码快照（采用独立 Shadow Git Ref / `git write-tree`，**不污染用户主分支 `git log`**）。
- **字段**：`checkpoint_id`、`label`、`git_tree_oid`、`agent_session_anchor`（关联底层 CLI 的 session/turn 锚点）、`disk_delta_bytes`、`changed_files_count`。
- **操作**：`查看与上个节点 Diff` / `回退到此节点`（同时回退代码快照与提示会话上下文状态）。

#### (3) 验收卡（Acceptance Card）
触发场景：任务进入 `done` 状态时生成。
- **字段**：`summary`（3 句以内人话总结改了什么、是否跑过测试）、`changed_files`（增删行数统计）、`disk_usage_bytes`（当前 Worktree 实际占盘）、`test_status`（`passed | failed | skipped | unknown`）、`review_comments`（行内批注列表）。
- **核心操作闭环（支持行内 Diff 批注打回）**：
  1. 点击 `查看 Diff` 打开抽屉，按文件逐行审阅（类似 GitHub PR Review）。
  2. 可在任意代码行留下 Markdown 批注（如“这里需要判空”、“复用 utils 里的 helper”）。
  3. 点击 `打包批注打回修改`：Kerb 自动将所有行内批注（带文件路径、行号、上下文片段）组装成结构化反馈发回该任务 Worktree 继续修改，状态切至 `reviewing → running`。
  4. 审阅通过后点击 `合并回主分支`：执行本地 merge，验证无误后按安全判据回收 Worktree 并记录占盘释放量。

---

## 5. 注意力路由与通知纪律（极度克制）

借鉴 **Orca**（`src/renderer/src/attention/`）与 **Warp** 的低噪 Toast 规范：
1. **唯一允许打扰的 2 类状态**：仅在任务跃迁至 **`blocked`** 或 **`failed`** 时发送系统原生通知与应用内浮动 Toast。**`done` 和 `running` 绝不弹窗抢焦点**（`done` 只在左侧栏“已完成待验收”组安静显示计数与卡片）。
2. **Toast 上限与节奏**：应用内同屏最多展示 **2 条** Toast；新通知到达时挤掉最旧的；鼠标悬停暂停自动消失；点击直接跳转到对应任务并定位到拍板卡。
3. **自动消红点（Auto-Ack）**：当用户主动切换到某任务且窗口处于前台聚焦状态时，自动清除该任务的未读告警标记，不要求用户额外点“标为已读”。
4. **单任务静音**：支持对某个正在调试的任务临时静音，静音期间仍会更新左侧状态栏，但不弹通知和 Toast。

---

## 6. Quota-as-Attention（任务级配额与安全回收）

### 6.1 默认均衡型软配额（可在设置 / 任务模板中调整）
新建任务时默认赋予以下预算：

| 配额维度 | 默认阈值 | 触发后的动作 |
| :--- | :--- | :--- |
| **磁盘增量上限** | **1 GB**（相对 Worktree 初始化基线） | 暂停子进程，弹出**拍板卡**：展示当前增量与主要占用目录，提供 `[批准 +1GB]` / `[清理缓存]` / `[拒绝并换方案]`。 |
| **单命令超时** | **10 分钟** | 中止当前超时命令，标记警告并交由 Agent 处理或升级为 `blocked`。 |
| **连续报错 / 死循环熔断** | **连续 3 次报错**（或同一命令重复失败） | 立即暂停并转入 `failed / blocked`，弹出拍板卡附上 3 次失败摘要，避免烧干 Token 和 I/O。 |

### 6.2 监控与实现策略
- **目录增量监控**：参考 `refs/t3code/native/resource-monitor/`（纯 Rust），对各 Worktree 目录做低开销增量统计（结合文件变更通知与节流扫描，避免频繁全盘 `du` 拖慢本机）。
- **依赖瘦身**：优先利用宿主机全局包缓存去重（如 `pnpm` store / `uv` cache），不在 Worktree 里盲目全量复制依赖。

### 6.3 Worktree 合并即回收：5 条安全判据
借鉴 `rex-workspaces` 的克制设计，任务合并或废弃后，**同时满足以下 5 条**才自动删除 Worktree 目录（否则弹出提示交由用户确认）：
1. 该 Worktree 确实由 Kerb 创建（有记录且路径匹配托管目录）。
2. 工作区无未提交的脏改动（`git status --porcelain` 为空）。
3. 该分支所有提交已合入目标主分支或已推送到远端。
4. Worktree 内无残留运行中的子进程。
5. 该 Worktree 未被锁定。

---

## 7. 技术架构、协议与 SQLite Schema

### 7.1 技术栈
- **桌面壳 + 后端内核**：**Tauri v2（Rust）**
- **前端界面**：**SolidJS + TypeScript**（复用 Shiki、Markdown、Diff 视图组件，无虚拟 DOM 开销）
- **持久化**：**SQLite**（WAL 模式，`append-only` 事件流 + 任务当前状态物化表）
- **首个接入协议**：**OpenCode / ACP（Agent Client Protocol）**，同时在 Rust 侧保留统一 `AgentAdapter` trait，确保后续扩展 Claude Code / Codex 时上层控制面和 UI 零改动。

### 7.2 推荐 Rust Crate / 模块分层（借鉴 Warp `local_control` + OpenCode `features/`）
```text
src-tauri/src/
├── protocol/        # UI 无关的核心类型：TaskState、HarnessEvent、CardPayload、UUIDv7 ID
├── store/           # SQLite append-only EventStore、迁移与查询（参考 t3code）
├── adapters/        # AgentAdapter trait + opencode_acp 适配器（参考 t3code / orca）
├── worktree/        # git worktree 创建、Shadow Checkpoint、Diff 查询、5 条件安全回收（参考 herdr）
├── quota/           # 磁盘增量监控、命令超时、连续报错计数与熔断（参考 t3code resource-monitor）
├── attention/       # 状态变更通知过滤、自动消红点、静音状态（参考 orca / warp）
└── commands/        # 薄 Tauri IPC 暴露层 + 事件推送（EventHub）
```

### 7.3 统一事件流 Schema（`HarnessEvent` 核心字段）
所有主键采用 **UUIDv7**（天生按时间递增，适合 SQLite `append-only` 索引）：

```json
{
  "event_id": "0194xxxx-xxxx-7xxx-xxxx-xxxxxxxxxxxx",
  "seq": 42,
  "task_id": "0194xxxx-xxxx-7xxx-xxxx-xxxxxxxxxxxx",
  "timestamp": "2026-12-28T16:20:00+09:00",
  "source": "adapter:opencode | harness | coordinator | user",
  "kind": "state_changed | tool_call_batch | message | decision_required | decision_resolved | checkpoint_created | acceptance_ready | review_comments_sent | quota_warning | error",
  "payload": {}
}
```

**关键 Payload 约定**：
- `decision_required`：`{ card_id, kind: "permission"|"question"|"quota"|"error", summary, context_preview, actions: [{ id, label, style }] }`
- `tool_call_batch`：`{ count, label, duration_ms, items: [{ tool, summary, status, raw_ref }] }`（前端默认折叠为一行细灰条）
- `checkpoint_created`：`{ checkpoint_id, label, git_tree_oid, session_anchor, changed_files_count, disk_delta_bytes }`
- `acceptance_ready`：`{ summary, changed_files: [{ path, added, deleted }], disk_usage_bytes, test_status }`
- `review_comments_sent`：`{ comments: [{ path, line, side, body }] }`

### 7.4 SQLite 核心表结构草案
1. `projects`：`id (UUIDv7)`, `name`, `repo_path`, `default_branch`, `coordinator_instructions`, `created_at`
2. `tasks`（物化投影，便于左侧栏秒开）：`id (UUIDv7)`, `project_id`, `title`, `state`, `worktree_path`, `branch_name`, `adapter_kind`, `session_id`, `quota_disk_limit_bytes`, `quota_timeout_secs`, `quota_max_errors`, `disk_usage_bytes`, `unread_alert`, `muted`, `created_at`, `updated_at`
3. `events`（`append-only` 唯一事实源）：`event_id (UUIDv7)`, `seq (INTEGER AUTOINCREMENT)`, `task_id`, `source`, `kind`, `payload_json`, `created_at`（建索引 `(task_id, seq)`）
4. `checkpoints`：`id (UUIDv7)`, `task_id`, `label`, `git_tree_oid`, `session_anchor`, `disk_delta_bytes`, `created_at`
5. `review_comments`：`id (UUIDv7)`, `task_id`, `file_path`, `line_number`, `side`, `body`, `status (draft|sent|resolved)`, `created_at`

---

## 8. MVP 实施路线图与验收标准

| 阶段 | 核心交付 | 验收标准（Exit Criteria） |
| :--- | :--- | :--- |
| **M0：骨架与协议落地** | 初始化 `Tauri v2 + SolidJS` 项目；落地 `protocol`、`store`（SQLite WAL + `events` 表）及 `EventHub` 推送。 | 启动秒开；能写入模拟事件并按状态分组渲染极简 2 栏 UI，重启 App 后历史完整保留。 |
| **M1：打通 OpenCode / ACP 单任务闭环** | 实现 `opencode_acp` 适配器 + `worktree` 创建；跑通“新建任务 → 监听事件流 → 底噪折叠成细灰条 → 拍板卡允许/拒绝 → 完成进待验收”。 | 能在真实仓库里独立 Worktree 跑完一次改码任务，过程噪音默认折叠，卡住时可点击拍板卡继续执行。 |
| **M2：验收卡行内 Diff 批注 + Checkpoint + 配额熔断** | 接入 Diff 抽屉与行内批注打回流程；实现 Shadow Git Tree Checkpoint 与回退；接入 1GB 磁盘增量、10min 超时、3 次报错熔断与 Toast（≤2 条）。 | 能在 Diff 抽屉批注并成功打回给任务继续改；人为制造超时或报错能准确暂停并弹拍板卡；合并后满足 5 条件自动清理 Worktree。 |
| **M3：主控对话 Bot 异步调度** | 接入项目级主控对话入口（模型全局统一配置），支持在连续对话中并行派发多个 Worktree 任务并接收关键状态跃迁卡片。 | 同一项目可同时并行跑 ≥3 个 Worktree 任务互不干扰，主控 Bot 随时可对话且只在 `Blocked/Failed/Done` 汇报。 |

---

## 9. 参考资料映射（随时查阅 `refs/`）

| 模块 | 直接参考路径 |
| :--- | :--- |
| 状态机与 `done vs idle` | `refs/herdr/src/pane/state.rs`、`refs/rex.md`（OSC 7501） |
| SQLite `append-only` EventStore | `refs/t3code/apps/server/src/persistence/OrchestrationEventStore.ts` |
| OpenCode / ACP 适配器 | `refs/t3code/packages/provider-acp/`、`refs/orca/src/main/acp/` |
| 注意力路由 / 自动消红点 / Toast | `refs/orca/src/renderer/src/attention/`、`refs/warp.md` |
| Shadow Checkpoint & Diff | `refs/t3code/apps/server/src/checkpointing/`、`refs/opencode/packages/core/src/snapshot.ts` |
| 可折叠 Transcript & 黄金测试 | `refs/alma/electron/herdr/` |
| Rust 原生资源监控 & 磁盘回收 | `refs/t3code/native/resource-monitor/`、`refs/t3code/apps/server/src/storageCleanup.ts` |
| Worktree 生命周期与 5 条件回收 | `refs/herdr/src/worktree.rs`、`refs/rex.md`（`rex-workspaces`） |
| UI 无关本地控制协议 & 模块解耦 | `refs/warp.md`（`crates/local_control`）、`refs/opencode/packages/desktop/ARCHITECTURE.md` |

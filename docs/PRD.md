# Kerb 完整产品设计文档（PRD）

> **版本**：v1.1
> **更新日期**：2027-01-02
> **关联文档**：交互设计 [`UI_DESIGN.md`](./UI_DESIGN.md) · 贡献指南 [`CONTRIBUTING.md`](../CONTRIBUTING.md) · 参考与致谢见 [README](../README.md#致谢与参考)

---

## 1. 产品定位、核心原则与边界

### 1.1 产品定位
**Kerb** 是面向个人的**本地优先（Local-first）注意力控制台（Personal ADE）**，聚焦单机多任务并行场景下的三个核心问题：**保护人类注意力、管住执行状态、守住本机资源边界**。

### 1.2 核心哲学：“不造外设轮子，死磕 Harness 控制面”
- **直接复用成熟方案**：底层 Coding Agent（通过统一的 `AgentAdapter` trait 接入 OpenCode / ACP、Claude Code、Codex、Cursor、Pi 等无头 CLI）、Shiki 代码高亮、Diff 视图组件、Git Worktree 原生能力。
- **亲手打磨核心层**：确定性状态机、SQLite `append-only` 事件总线、注意力漏斗、任务级 Checkpoint、资源配额熔断（Quota-as-Attention）、以及验收卡行内 Diff 批注打回闭环。

### 1.3 明确不做（Non-Goals / MVP 及近期红线）
- 不做账号系统、云端同步、团队协作或他人围观。
- 不做跨设备 Harness 状态同步（多机异步开发交给 GitHub）。
- 不做拟人化多岗位聊天，只支持工程最小闭环三角（指挥官 → 工程师 → 审查官）。
- 不内置终端复用器（PTY 分屏）、内置 Chromium 浏览器或 Computer-Use 重外设。
- 不自建 LLM Runtime 与多供应商计费网关（模型与 Key **全局统一配置**，或直接沿用已登录 CLI 的配置）。

---

## 2. 核心概念与异步主控模型

### 小队协作的五条红线
1. 不猜分界。只识别 `/status`、`/plan` 和显式 `并行：` 列表。单选直接执行，单选 `/plan` 只预览一项完整需求；多选始终把完整需求和有序队员池交给一个只读 Lead。首席兼审查，工程师独立执行。
2. 不抢跑。Lead 看代码后经控制桥提交计划，只有 Focus Deck 确认才能进入执行。相同任务不得重复出动，未声明互不重叠的相对路径时串行派工。
3. 不在旧基线上审查。接力基于已提交的版本，汇总到独立 Lead 分支。审查和 Verify Gate 针对同一份实际补丁，合入前复核版本；摘要没有审批权。
4. 不绕过人。仅顶层计划、必要的拍板与最终验收进入主队列。内部失败先交 Lead；用户纠偏抢占等待，合入只由人通过验收卡触发。
5. 停止不可逆。先封闭入口，再取消整队并等待进程退出。超时不报已停写，迟到的事件不能重启或验收已停止的小队。

### 2.1 三层分工架构

| 层级 | 核心职责 | 实现方式 |
| :--- | :--- | :--- |
| **执行层（Task Worker）** | 读代码、改文件、跑命令、单任务内自修 | 后台托管无头 Coding Agent 子进程（OpenCode / ACP、Claude Code、Codex 等），与 **Git Worktree 1:1 绑定**，一口气干完一个独立任务。 |
| **控制与状态层（Harness 内核）** | 管秩序、守底线、存状态 | Rust 确定性代码驱动：Worktree 生命周期、SQLite `append-only` 事件流、Shadow Checkpoint、状态机流转、软配额监控与熔断。 |
| **调度与注意力层（主控对话 Bot）** | 承接用户自然语言指令、按单选/多选路口异步派发、关键跃迁汇报；不对自然语言做盲拆 | **非阻塞的对话入口**，同时在状态跃迁（`Blocked / Failed / Done`）时生成 3 句以内人话摘要、拍板卡或验收卡。 |

### 2.2 关键澄清：主控 Bot 不会串行卡住开发进度
针对“单项目一个主控会不会限制并行开发”的设计约束，Kerb 明确采用**“异步派发 + 全局统一模型配置”**：
1. **一个项目（Repo）对应一个常驻主控对话入口**：你可以持续和它聊新需求、改方向、查进度，**它本身不阻塞任何正在后台跑的 Worktree 任务**。
2. **职责是“调度器”，不是“串行工人”**：聊清楚一个需求后，主控 Bot 立即派发一个独立 Task（自动创建 Git Worktree + 独立 ACP 会话），后台并行执行；你紧接着可以继续让它派发第 2、第 3 个功能。
3. **角色可自定义，模型全局统一**：
   - 不写死固定的“总管人设”——主控 Bot 的汇报习惯和工作约束完全由你在交流或项目配置中自定义（存为可编辑指令）；需求拆解只由小队 Lead 在只读检索真实代码后提计划，主控 Bot 不做盲拆。
   - **模型配置全局统一**，不再给每个 Bot 或任务维护一套繁琐的独立模型路由（仅在未来确有需要时作为高级覆盖项开放）。
4. **汇报纪律**：主控 Bot 平时**静默隐身**（绝不播报“好的，我正在读取文件”）；只在 `Blocked`、`Failed`、`Done` 或配额触发时输出 **5 秒可读**的结构化卡片。

---

## 3. 确定性状态机与生命周期

综合借鉴 **Herdr**（`done` 与 `idle` 分离）和 **Rex OSC 7501**（免心跳 + 完成态保留），每个 Task 遵循以下严格状态机：

| 状态 | 含义 | 界面位置 | 生命周期规则 |
| :--- | :--- | :--- | :--- |
| `queued` | 已创建 Worktree，等待启动执行 | 不进队列（Who 浮层可见） | 启动进程后进入 `running`。 |
| `running` | 子进程执行中（可选带阶段名/进度） | 不进队列（Who 浮层可按需展开运行卡） | 进程退出或收到终态事件时离开此态；**免心跳**。 |
| `blocked` | 卡住等待人类拍板（附 `kind: permission \| question \| quota`） | **P0 拍板卡（队首聚焦）** | 用户提交决策并恢复执行后回到 `running`。 |
| `failed` | 执行报错、连续失败或超时熔断停止 | **P0 拍板卡（队首聚焦）** | **即使子进程已退出仍保留**，直到用户重试或归档。 |
| `done` | 已完成待验收（**用户尚未审阅确认**） | **P2 验收卡** | **即使子进程已退出仍保留**，直到用户查看确认或合并。 |
| `reviewing` | 用户在验收卡批注了行内 Diff 并打回修改 | 不进队列（Who 浮层可见） | 打回意见注入原 Worktree 会话，重新进入 `running`。 |
| `merged` | 已合并回主分支，触发安全回收 | 退场（Queue Zero） | 满足 5 条件安全检查后自动清理 Worktree 目录。 |
| `archived` | 用户主动放弃 / 取消并清理 | 退场（Queue Zero） | 同上，保留事件流与摘要供回溯。 |

> **核心语义细节（防漏单）**：`done`（跑完还没看过）与 `merged / archived`（已处理）严格区分；任务完成后只要用户没验收，它就会稳稳待在队列里，不会因为子进程退出而消失，也不能用 `Esc` 关掉。

---

## 4. 交互模型

主界面是一套「零列表 · 零过程 · 零历史」的注意力舞台（Focus Deck）：只承载拍板卡、方向确认卡与验收卡三类注意力卡，运行中的任务不进队列；卡片一经处理立刻退场，目标是 **Queue Zero**。完整的布局、卡片字段、键盘闭环与渲染纪律见 [`docs/UI_DESIGN.md`](./UI_DESIGN.md)。

---

## 5. 注意力路由与通知纪律（极度克制）

借鉴 **Orca** 与 **Warp** 的低噪 Toast 规范：
1. **唯一允许打扰的 2 类状态**：仅在任务跃迁至 **`blocked`** 或 **`failed`** 时发送系统原生通知与应用内浮动 Toast。**`done` 和 `running` 绝不弹窗抢焦点**（`done` 只以验收卡安静进入队列）。
2. **Toast 上限与节奏**：应用内同屏最多展示 **2 条** Toast；新通知到达时挤掉最旧的；鼠标悬停暂停自动消失；点击直接聚焦到对应卡片。
3. **自动消红点（Auto-Ack）**：当用户主动聚焦到某任务且窗口处于前台时，自动清除该任务的未读告警标记，不要求用户额外点“标为已读”。
4. **单任务静音**：支持对某个正在调试的任务临时静音，静音期间仍会更新胶囊计数与 Who 浮层，但不弹通知和 Toast。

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
- **目录增量监控**：对各 Worktree 目录做低开销增量统计（结合文件变更通知与节流扫描，避免频繁全盘 `du` 拖慢本机）。
- **依赖瘦身**：优先利用宿主机全局包缓存去重（如 `pnpm` store / `uv` cache），不在 Worktree 里盲目全量复制依赖。

### 6.3 Worktree 合并即回收：5 条安全判据
任务合并或废弃后，**同时满足以下 5 条**才自动删除 Worktree 目录（否则弹出提示交由用户确认）：
1. 该 Worktree 确实由 Kerb 创建（有记录且路径匹配托管目录）。
2. 工作区无未提交的脏改动（`git status --porcelain` 为空）。
3. 该分支所有提交已合入目标主分支或已推送到远端。
4. Worktree 内无残留运行中的子进程。
5. 该 Worktree 未被锁定。

---

## 7. 技术架构、协议与 SQLite Schema

### 7.1 技术栈
- **桌面壳 + 后端内核**：**Tauri v2（Rust）**
- **前端界面**：**SolidJS + TypeScript**（复用 Shiki 与 Diff 视图组件，无虚拟 DOM 开销）
- **持久化**：**SQLite**（WAL 模式，`append-only` 事件流 + 任务当前状态物化表）
- **Agent 接入**：Rust 侧统一 `AgentAdapter` trait，已接入 `opencode`（ACP）、`claude_code`、`codex`、`cursor`、`pi_cli`；新增 CLI 时上层控制面和 UI 零改动。

### 7.2 Rust 模块分层
```text
src-tauri/src/
├── protocol/        # UI 无关的核心类型：TaskState、HarnessEvent、CardPayload、UUIDv7 ID
├── store/           # SQLite append-only EventStore、版本迁移与查询
├── adapters/        # AgentAdapter trait 与各 CLI 适配器、进程与运行时管理
├── worktree/        # git worktree 创建、Shadow Checkpoint、Diff 查询、5 条件安全回收
├── quota/           # 磁盘增量监控、命令超时、连续报错计数与熔断
├── security/        # Vault Guard 规则引擎与 sandbox-exec 封装
├── attention/       # 状态变更通知过滤、自动消红点、静音状态
├── coordinator/     # 非阻塞主控调度、任务模板、确定性摘要器
├── harness/         # Harness DNA 路由策略、Lead 控制桥、验证门禁
├── event_hub/       # 事件广播总线
└── commands/        # 薄 Tauri IPC 暴露层（Live / Demo 门禁）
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
2. `tasks`（物化投影，便于界面秒开）：`id (UUIDv7)`, `project_id`, `title`, `state`, `worktree_path`, `branch_name`, `adapter_kind`, `session_id`, `quota_disk_limit_bytes`, `quota_timeout_secs`, `quota_max_errors`, `disk_usage_bytes`, `unread_alert`, `muted`, `created_at`, `updated_at`
3. `events`（`append-only` 唯一事实源）：`event_id (UUIDv7)`, `seq (INTEGER AUTOINCREMENT)`, `task_id`, `source`, `kind`, `payload_json`, `created_at`（建索引 `(task_id, seq)`）
4. `checkpoints`：`id (UUIDv7)`, `task_id`, `label`, `git_tree_oid`, `session_anchor`, `disk_delta_bytes`, `created_at`
5. `review_comments`：`id (UUIDv7)`, `task_id`, `file_path`, `line_number`, `side`, `body`, `status (draft|sent|resolved)`, `created_at`


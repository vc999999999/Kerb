# Kerb 后续完整开发规划（M4 – M7）

> **版本**：v2.0（MVP 后继完整开发路线）
> **更新日期**：2026-12-28
> **前置基线**：M0–M3 核心闭环 + 多项目 `ALL` 聚合视图 + Endfield × ZZZ 双主题视觉系统已完成
> **关联文档**：[`PRD.md`](./PRD.md) · [`UI_DESIGN.md`](./UI_DESIGN.md) · [`ade.md`](../ade.md)

---

## 0. 当前基线盘点（已完成 vs. 缺口）

### 已落地能力（可运行基线）
- **状态与存储层**：SQLite WAL 模式 `append-only` 事件流（`projects / tasks / events / checkpoints / review_comments / meta`），重启完整保留历史。
- **执行与隔离层**：OpenCode / ACP stdio 适配器（支持建会话期取消）、Git Worktree 1:1 隔离、Shadow Git Tree Checkpoint（Diff + 回退）、5 条件安全合并回收。
- **资源与注意力层**：1GB 磁盘增量 / 10min 超时 / 3 次报错熔断 + 缓存清理；低噪 Toast（同屏 ≤2、悬停暂停、聚焦 Auto-Ack）。
- **多项目与主控**：默认 `ALL` 跨项目聚合 + 顶栏项目筛选胶囊 + `@项目名` 派发路由；非阻塞规则型 Coordinator（支持拆批与查进度）。

### 距离「每天主力使用」的 4 个核心缺口
1. **日常鲁棒性不足**：缺少系统原生通知（窗口在后台时看不到阻塞）、重启后的孤儿 `running` 任务恢复、实时 Diff 与语法高亮、以及 Git 合并冲突的闭环处理。
2. **主控仍是纯规则拆词**：还不能理解模糊大需求、自动读仓库上下文拆出无冲突子任务，也不能把冗长报错压缩成 3 句人话。
3. **单一 Adapter 绑定**：目前仅落地了 `opencode_acp`，尚未接入 `claude` / `codex` 等主流无头 CLI。
4. **工程化收口缺失**：缺少 SQLite Schema 版本迁移机制、冷事件压缩与 macOS 正式分发打包流程。

---

## 1. M4：日常主力可用性加固（Daily-Driver Hardening）

**目标**：让 Kerb 在真实多仓库并行开发时稳定、顺手、不丢状态、不卡合并。

### 1.1 系统原生通知（仅 `blocked` / `failed`）
- **后端**：引入 `tauri-plugin-notification`，在 `EventHub::publish` 路径联动 `attention::evaluate_toast`。
- **触发纪律**：仅当 `(kind == DecisionRequired || kind == Error)` 且 `!task.muted` 且 **主窗口未聚焦** 时发 OS 通知；`done` 和 `running` 严禁弹系统通知。
- **点击联动**：点击系统通知唤醒窗口并 emit `kerb://focus-task`，前端自动选中该任务并滚动到最新拍板卡。

### 1.2 重启恢复与孤儿清理（Crash Reconciliation）
- **启动自检**（`lib.rs` setup 阶段执行）：
  - 扫描 SQLite 中状态为 `running` / `reviewing` / `queued` 的任务（App 重启后这些子进程已不存在）。
  - 自动追加一条 `StateChanged(to: "failed", stage: "应用重启中断 · 待恢复")` 事件，避免左侧栏出现永远卡死的假 `RUNNING` 任务。
  - 在任务顶栏提供一键 `恢复继续`（沿用原 `session_id` 重新 `session/load` 续跑）。
- **孤儿 Worktree 体检**：新增 `scan_orphan_worktrees` command，扫描 `~/.kerb/wt/` 下已不在活跃任务表中的目录，在设置弹窗提供一键清理并显示可释放空间。

### 1.3 Diff 抽屉升级（实时 Diff + Shiki 语法高亮）
- **实时 Diff 接口**：新增 `get_task_live_diff(task_id)` command，对任意状态（不仅是 `done`）的真实 Worktree 执行 `git diff HEAD`（含未跟踪新文件），随时可点 `D` 抽查 Agent 正在改什么。
- **高亮与性能保护**：
  - 前端接入 `shiki`（按需加载常见语言 bundle，自动适配 `CARBON` / `PAPER` 双主题）。
  - 单文件超过 2,000 行或二进制文件自动折叠提示，防止大产物撑卡 WebView。

### 1.4 合并冲突闭环（Merge Conflict Recovery）
- 修改 `worktree::merge_and_recycle`：
  - 当 `git merge` 返回冲突时，立即提取冲突文件清单并执行 `git merge --abort` 保持主分支干净。
  - 向该任务写入一条 `DecisionRequired(kind: "error", summary: "合入主分支时与以下文件冲突：...")`，提供两个按钮：
    - `[Y] 交给 Agent 自动 Rebase 解决`（注入冲突文件清单，重新拉起 ACP 会话执行 rebase 并复测）
    - `[N] 暂不合并，保留 Worktree 手动处理`

### 1.5 原生目录选择器
- 引入 `tauri-plugin-dialog`，在 `RepoConfigModal` 的 `+ 添加项目` 和 `重绑` 旁边提供「浏览文件夹」按钮，选中目录后自动校验 `.git` 并填入路径。

### M4 验收标准
- 窗口切到后台时，任务触发配额/权限卡点能收到 macOS 原生通知，点通知直达拍板卡；任务进入 `done` 不弹任何系统通知。
- 强杀 App 后重启，所有先前 `running` 任务自动转为可一键恢复状态，无僵尸运行态。
- 人为制造主分支同文件改动触发合并冲突，可一键交由 Agent 自动 rebase 解决并完成 5 条件安全回收。

---

## 2. M5：真·智能主控（LLM Coordinator）与任务模板

**目标**：把主控从「分号拆词器」升级为真正懂仓库结构的非阻塞调度器，同时保持 100% 静默纪律。

### 2.1 智能拆解与派发确认卡（Plan Preview Card）
- **交互流**：
  1. 用户在主控输入一个模糊大需求（如「给用户模块补上 OAuth 登录和刷新令牌，顺便修一下旧的测试」）。
  2. 主控在只读模式下调用全局配置的 CLI/模型，结合目标仓库目录结构分析文件边界，生成 **Plan Preview Card**（包含 2~4 个互不冲突的子任务标题、预计改动路径范围、推荐配额）。
  3. 用户可删改子任务条目，按 `Y` 确认后才批量并发创建 Worktree 并拉起后台 Worker。
  4. 简单明确的单句指令或显式 `并行推进：A；B` 仍走零延迟直发通道，不增加多余确认步。

### 2.2 关键跃迁 3 句人话摘要器
- 在 `coordinator::report_task_transition` 中引入可选的异步摘要通道：
  - 任务进入 `done`：读取 `git diff --stat` + 最后一轮 Agent 输出 + 测试退出码，压缩为「改了什么 / 测了什么 / 占盘多少」3 句以内人话写入验收卡。
  - 任务进入 `failed` / `blocked`：将冗长编译器/堆栈日志提炼为 1~2 句根因摘要 + 关键错误行片段，原始日志收进折叠区。

### 2.3 任务模板（Task Templates）
按 `ade.md` 的原则：**底层不拆岗位，用模板注约束与默认配额**。

| 模板 | 注入约束摘要 | 默认软配额覆盖 |
| :--- | :--- | :--- |
| `修 Bug` | 先复现再最小化修复，必须补回归单测 | 磁盘 512MB · 超时 5min · 报错 3 次 |
| `写功能` | 遵循现有模块边界与代码风格，完成自测 | 磁盘 1GB · 超时 10min · 报错 3 次 |
| `重构` | 保持外部行为等价，分步小改动并频繁 Checkpoint | 磁盘 1GB · 超时 10min · 报错 3 次 |
| `补单测` | 仅改动测试文件，严禁修改业务逻辑源码 | 磁盘 512MB · 超时 5min · 报错 2 次 |

- 支持在主控输入 `/bug`、`/feat`、`/refactor`、`/test` 快速挂模板，或通过 `⌘K` 选用。

### M5 验收标准
- 输入复合需求能输出清晰的 Plan Preview Card，确认后一键并发拉起多个无文件冲突的 Worktree。
- 验收卡与报错拍板卡阅读时间稳定控制在 5 秒以内。

---

## 3. M6：多 Agent Adapter 生态与安全纵深

**目标**：解除对单一 CLI 的强绑定，补齐高危操作与密钥治理。

### 3.1 多 Agent Adapter 实现（统一 `AgentAdapter` Trait）
在 `src-tauri/src/adapters/` 下实现统一 trait，上层状态机、事件总线、UI 零改动：
- **`opencode_acp`**（已有，持续维护）
- **`claude_code`**：封装 `claude -p --output-format stream-json --verbose`，映射 tool_use / tool_result / permission / final result 到 `HarnessEvent`。
- **`codex`**：封装 `codex exec --json`，统一映射事件流与会话续跑锚点。
- **配置入口**：在全局设置选择默认 Adapter（可选在项目级覆盖），保持极简。

### 3.2 高危命令与密钥按需审批（Vault Guard）
- **高危动作拦截**：在 Adapter 权限回调或命令预检层识别高风险模式（如 `rm -rf`、`git push --force`、`DROP TABLE`、写 Worktree 外路径、读取 `.env` / 密钥文件），强制升级为 `DecisionRequired(kind: "permission")`。
- **按需授权作用域**：拍板卡提供 `[Y] 仅本次允许` / `[E] 本任务内允许同类操作` / `[N] 拒绝并要求换方案`，记录到 `events` 表可追溯。

### 3.3 依赖瘦身与系统级轻隔离（macOS 可选）
- **包管理器缓存复用**：创建 Worktree 时自动检测 `pnpm-lock.yaml` / `uv.lock` / `Cargo.toml`，注入全局 store/target 共享环境变量（如 `CARGO_TARGET_DIR` 可选共享或独立策略），避免多 Worktree 重复编译吃爆 SSD。
- **可选 `sandbox-exec`（macOS）**：设置中提供实验性开关，启用后为 Worker 子进程套上只允许写入当前 Worktree 路径与 `/tmp` 的 seatbelt profile。

### M6 验收标准
- 同一台机器可在 OpenCode / Claude Code / Codex 之间无感切换，任务卡片流、Checkpoint、Diff 批注和配额熔断体验完全一致。
- 触发越界写文件或高危命令时稳定拦截并弹出拍板卡。

---

## 4. M7：数据演进、性能护城河与正式分发

**目标**：保证 Kerb 长期使用半年以上依然秒开，并具备可分发、可升级的工程品质。

### 4.1 SQLite 增量迁移框架
- 基于 `PRAGMA user_version` 实现有序 migration 脚本（`src-tauri/src/store/migrations/`），每次启动自动平滑升级旧库，确保未来加字段（如 `task_template`、`adapter_kind` 扩展、索引优化）不丢历史数据。

### 4.2 冷数据压缩与大日志外置
- 超过 30 天且已 `merged / archived` 的任务：`tool_call_batch` 原始明细按需归档/裁剪，仅保留状态跃迁、拍板记录、验收摘要与 Checkpoint 索引。
- 单条超长命令输出（> 64 KB）落盘到 `~/.kerb/blobs/<event_id>.log`，SQLite 中只存预览与 `raw_ref`，防止数据库膨胀拖慢启动。

### 4.3 打包、签名与自动化回归
- **CI 流水线**（`.github/workflows/ci.yml`）：PR/Push 自动跑 `cargo fmt --check`、`cargo clippy`、`cargo test`、`pnpm build`。
- **macOS 发行版**：完善 Tauri `bundle` 配置（App 图标、Apple Silicon / Universal `.dmg`、自动更新 endpoint 预留）。

---

## 5. 协议扩展与 SQLite 增量迁移规范

为了在不破坏 M0–M3 存量数据库的前提下支撑 M4–M7，所有新能力严格通过 **协议增量 + `PRAGMA user_version` 迁移** 演进。

### 5.1 新增 `EventKind` 与 Payload 约定

| 新增 `EventKind` | 触发来源 | 核心 Payload 字段 | 前端渲染行为 |
| :--- | :--- | :--- | :--- |
| `crash_recovered` | `harness` | `{ previous_state, reason, resumable: bool, session_id }` | 渲染为简洁系统提示条，附 `[一键恢复]` 按钮 |
| `plan_proposed` | `coordinator` | `{ plan_id, user_prompt, tasks: [{ temp_id, title, prompt, template, paths_hint, disk_limit_mb }], conflict_notes }` | 在主控流渲染 **Plan Preview Card**，支持勾选/删改后按 `Y` 派发 |
| `plan_confirmed` | `user` | `{ plan_id, dispatched_task_ids: string[] }` | 将对应 `plan_proposed` 卡片折叠为已派发记录 |
| `conflict_detected` | `harness` | `{ target_branch, conflict_files: string[], card_id }` | 触发 `DecisionRequired` 卡片，支持交由 Agent 自动 Rebase |
| `blob_offloaded` | `harness` | `{ original_event_id, blob_path, byte_size, preview }` | 折叠底噪展开时按需懒加载磁盘日志 |

### 5.2 SQLite 版本迁移序列（`src-tauri/src/store/migrations/`）

```sql
-- Migration v1 -> v2 (M4 / M5: 任务模板、默认 Adapter、外部日志引用)
ALTER TABLE projects ADD COLUMN default_adapter TEXT NOT NULL DEFAULT 'opencode';
ALTER TABLE tasks ADD COLUMN template_kind TEXT NOT NULL DEFAULT 'feat';
ALTER TABLE tasks ADD COLUMN last_error_summary TEXT;
CREATE INDEX IF NOT EXISTS idx_tasks_project_state ON tasks(project_id, state);
CREATE INDEX IF NOT EXISTS idx_events_task_seq ON events(task_id, seq);

-- Migration v2 -> v3 (M6: 任务级权限白名单记忆与 Vault 审计)
CREATE TABLE IF NOT EXISTS permission_grants (
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    scope TEXT NOT NULL,         -- 'once' | 'task_session'
    rule_pattern TEXT NOT NULL,  -- e.g. 'cmd:pnpm test*' or 'env:STAGING_TOKEN'
    granted_at TEXT NOT NULL,
    expires_at TEXT,
    FOREIGN KEY(task_id) REFERENCES tasks(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_grants_task ON permission_grants(task_id);
```

- **迁移执行铁律**：每次 `EventStore::open()` 先读 `PRAGMA user_version`，在单个事务内按版本号顺序执行未应用的 SQL，失败自动回滚并保留原库；升级前自动备份 `kerb.db` 为 `kerb.db.bak-v<N>`。

---

## 6. 统一 `AgentAdapter` Trait 与多 CLI 映射矩阵（M6）

### 6.1 核心 Trait 契约（`src-tauri/src/adapters/mod.rs`）

```rust
#[async_trait::async_trait]
pub trait AgentAdapter: Send + Sync {
    /// 适配器标识: "opencode" | "claude_code" | "codex"
    fn kind(&self) -> &'static str;

    /// 探测本机可执行文件与版本，用于顶栏 LIVE/DEMO 判定
    fn probe_binary(&self, override_path: Option<&str>) -> Option<PathBuf>;

    /// 启动或续跑一个任务回合；内部负责把原生流翻译为 HarnessEvent 写入 store/hub
    async fn run_turn(
        &self,
        ctx: AdapterRunContext, // 包含 task, prompt, store, hub, cancel_rx, pending_decisions
    ) -> Result<TurnOutcome, AdapterError>;
}
```

### 6.2 三大 CLI 原生协议到 `HarnessEvent` 映射表

| Kerb 统一事件 | `opencode acp` (JSON-RPC) | `claude -p --output-format stream-json` | `codex exec --json` |
| :--- | :--- | :--- | :--- |
| 会话锚点 (`session_id`) | `session/new` 返回 `sessionId` | `system.init.session_id`（续跑用 `--resume`） | `thread.started.thread_id`（续跑用 `resume`） |
| 折叠底噪 (`tool_call_batch`) | `session/update` (`tool_call` / `tool_call_update`) | `assistant.message.content[type=tool_use]` + `user.tool_result` | `item.completed` (`command_execution` / `file_change`) |
| 拍板卡 (`decision_required`) | `session/request_permission` | 权限拦截钩子 / 工具需要确认事件 | 命令审批回调 / 非零退出熔断 |
| 过程文本 | `agent_message_chunk`（聚合成最终摘要，不刷屏） | `assistant.message.content[type=text]` | `item.completed` (`agent_message`) |
| 完成验收 (`acceptance_ready`) | `session/prompt` 返回 `end_turn` + Git Diff | `result` (`subtype=success`) + Git Diff | `turn.completed` + Git Diff |
| 强制取消 | `cancel_rx` 立即 `child.kill()` + 清理 `pending_decisions` | `cancel_rx` 发 `SIGINT` → 2s 后 `SIGKILL` | `cancel_rx` 发 `SIGTERM` → 2s 后 `SIGKILL` |

---

## 7. 实时 Diff、合并冲突闭环与依赖瘦身规范（M4 / M6）

### 7.1 任意状态的实时 Diff 算法（`get_task_live_diff`）
为解决「任务还在 `running` 或 `blocked` 时想提前抽查改了什么」的痛点，且不污染用户 Git 索引：
1. 在临时索引文件（`GIT_INDEX_FILE=<tmp>`）上执行 `git read-tree HEAD` + `git add -A`（仅扫描当前 Worktree），与 `HEAD` 做 `git diff --cached --unified=3 --no-color`。
2. 既能完整包含**新建未跟踪文件**，又绝不改动 Worktree 真实的 `.git/index`。
3. 保护阈值：
   - 检测 `Binary files ... differ` 直接标记为 `[BINARY FILE]`，不解析正文。
   - 单文件 Diff 行数 > 2,000 行时截断尾部并附 `已省略 N 行（可在外部编辑器查看完整文件）`。

### 7.2 合并冲突自动恢复流程
```text
用户点「确认合并」
  └─▶ git merge --no-ff <branch>
        ├─ 成功 ─▶ 校验 5 条件安全判据 ─▶ 回收 Worktree ─▶ 任务转 merged
        └─ 冲突 ─▶ 提取 git diff --name-only --diff-filter=U
                 ─▶ git merge --abort（确保主分支 100% 干净）
                 ─▶ 写入 conflict_detected + DecisionRequired(kind: error)
                      ├─ 用户按 Y「交给 Agent Rebase」
                      │    └─ 注入冲突文件列表 + 主分支名，拉起 ACP 回合执行 rebase & 重跑测试
                      └─ 用户按 N「手动处理」
                           └─ 保留 Worktree 与分支，任务停留在 done 供外部处理
```

### 7.3 多 Worktree 依赖瘦身策略
避免同时开 4 个 Worktree 时 SSD 被 `node_modules` / `target/` 瞬间撑爆：
- **Node / pnpm**：默认透传宿主机 `PNPM_STORE_DIR`（硬链接去重，几乎零额外占盘）；禁止直接软链整个 `node_modules`。
- **Python / uv**：透传 `UV_CACHE_DIR` 与 `UV_LINK_MODE=hardlink`。
- **Rust / Cargo**：在全局设置提供 `CARGO_TARGET_DIR` 策略开关（`独立目录，隔离最稳` vs. `按项目共享 target 缓存，省 80% 磁盘`）。

---

## 8. LLM 主控调度与 3 句人话摘要设计（M5）

### 8.1 直发通道 vs. 智能拆解通道的判定边界
为了不拖慢简单操作的响应速度，主控输入分两条快慢路径：
- **快路径（0ms LLM 等待，直接派发）**：
  - 命中状态查询（`查进度` / `/status`）
  - 显式多任务分隔（`并行推进：A；B；C` 或多行列表）
  - 明确带模板前缀（`/bug ...`、`/test ...`）且字数较短的单点任务
- **慢路径（LLM 只读规划 → Plan Preview Card）**：
  - 用户显式以 `/plan ...` 开头，或输入超过 1 句且包含多个动作目标的复合需求。
  - 规划时只给主控注入：仓库顶层目录树（深度 ≤ 3）+ 最近 10 条 commit 标题 + 活跃任务正在改动的文件列表（用于主动规避文件冲突）。
  - 强制输出严格 JSON Schema，超时（> 15s）或解析失败时自动降级回单任务直发，绝不卡死输入框。

### 8.2 3 句人话摘要器（降级兜底）
- 仅在 `Running → Done` 和 `Running → Blocked/Failed` 时异步触发，限制最大输出 120 字 / 3 句。
- 若本机断网、模型限流或超时（> 8s），立即回退到确定性模板摘要（例如 `已修改 3 个文件（+84 / -12），占盘 128 MB，等待验收。`），保证验收卡秒出。

---

## 9. 安全防线与 Vault Guard 策略引擎（M6）

### 9.1 高危模式拦截规则（默认内置，可在设置扩展）
在工具调用进入执行前或权限回调到达时匹配：
1. **破坏性命令**：`rm -rf /`、`rm -rf ~`、`git push --force`、`git reset --hard`（主分支）、`DROP TABLE` / `TRUNCATE`。
2. **越界路径访问**：目标绝对路径经 `canonicalize` 后不在 `worktree_path` 与 `/tmp` 范围内（防止 Agent 误改主仓库或其他项目文件）。
3. **敏感凭据读取**：读取 `.env*`、`~/.ssh/*`、`~/.aws/*`、`*secret*` / `*token*` 文件或请求注入部署密钥。

命中任意一条即暂停执行并生成 `DecisionRequired(kind: "permission")`，展示具体命令/路径，由用户按 `Y / E / N` 拍板。

### 9.2 macOS 可选 `sandbox-exec` 写隔离模板（实验性）
启用后，通过动态生成临时 seatbelt profile 包裹 Worker 子进程：
```scheme
(version 1)
(allow default)
(deny file-write* (subpath "/Users"))
(allow file-write*
  (subpath "{{WORKTREE_CANONICAL_PATH}}")
  (subpath "/tmp")
  (subpath "/private/tmp")
  (subpath "{{PKG_CACHE_DIR}}"))
```
- 读权限保持放开（兼容工具链与共享依赖），**写权限严格锁死在当前 Worktree 与缓存目录**，彻底杜绝并行 Agent 互相踩文件。

---

## 10. 性能预算、测试矩阵与远期演进（M7 & Post-v1.0）

### 10.1 关键性能红线（SLO）

| 指标 | 目标红线 | 保障手段 |
| :--- | :--- | :--- |
| 冷启动到首屏可交互 | `< 300 ms` | SQLite WAL 索引读取 + 异步探测 CLI 二进制 |
| 左侧栏切换任务 | `< 16 ms`（无感秒切） | 内存缓存 `taskDetails` + SolidJS 细粒度更新 |
| 打开 500 行 Diff 抽屉 | `< 100 ms` | 按当前激活文件懒高亮（Shiki），非激活 Tab 不渲染 |
| 空闲常驻内存（含 WebView） | `< 180 MB` | 无常驻 PTY / 浏览器实例，冷日志外置 `~/.kerb/blobs` |

### 10.2 自动化测试矩阵

| 层级 | 覆盖范围 | 执行命令 |
| :--- | :--- | :--- |
| Rust 单元测试 | SQLite 迁移、状态机投影、Worktree 5 条件安全校验、配额熔断、高危命令规则引擎 | `cd src-tauri && cargo test --lib` |
| Rust Mock-CLI 集成测试 | `opencode_acp` / `claude_code` / `codex` 三套 Mock 脚本端到端闭环（权限、取消、冲突、3 错熔断） | `cd src-tauri && cargo test --test '*'` |
| 前端静态检查与构建 | TypeScript 严格类型校验 + Vite 生产打包 | `pnpm build` |
| 实机狗粮清单（发版前） | 同时挂 ≥2 个真实仓库各跑 2 个并行任务，验证跨项目 `ALL` 聚合、OS 通知、合并冲突自愈、重开恢复 | 手动走查 Checklist |

### 10.3 Post-v1.0 远期候选（明确不阻塞 M4–M7）
以下能力仅在 M4–M7 全部稳定成为日常主力后再评估是否开启：
- **长任务旁路提问（`/btw`）与一键 Handoff**：在不污染主会话上下文的前提下临时插问，或把超长任务一键交接给全新上下文续跑。
- **多账号/Key 限流故障切换（Account Pool）**：当单账号触发 5 小时/周限额时自动切备用 Key 续跑。
- **Local-first 移动端远程拍板（`iroh` P2P）**：出门在外通过端到端加密直连手机端，仅做「看拍板卡按 `Y/N`、看验收卡点 `Merge`」，聊天与代码永不上云。

---

## 11. 推荐推进顺序

建议按以下节奏小步快跑，每完成一个子模块就在真实项目里狗粮测试（dogfooding）：

1. **第一批（M4.1 + M4.2 + M4.5）**：原生文件夹选择 + 重启孤儿恢复 + macOS 原生通知 —— 改动小、立刻解决日常使用痛点。
2. **第二批（M4.3 + M4.4）**：实时 Diff + Shiki 高亮 + 合并冲突自动打回闭环 —— 把「写完 → 看 Diff → 批注 → 合并回收」这条主干打磨到极致。
3. **第三批（M5）**：LLM 主控拆解 Plan Preview Card + 3 句人话摘要 + 4 个内置任务模板。
4. **第四批（M6）**：接入 `claude_code` / `codex` Adapter、Vault 高危审批、依赖瘦身与可选 `sandbox-exec`。
5. **第五批（M7）**：SQLite `user_version` 迁移框架、冷日志外置、CI 流水线与 macOS `.dmg` 正式打包。

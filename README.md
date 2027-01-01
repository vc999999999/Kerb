# Kerb — Local-first Personal ADE & Attention Console

**Kerb** 是面向个人的本地优先（Local-first）注意力控制台，基于 **Tauri v2（Rust）** + **SolidJS + TypeScript** + **SQLite（WAL 模式）** 构建。聚焦单机多任务并行场景下的三个核心问题：**保护人类注意力、管住执行状态、守住本机资源边界**。

## 核心机制

- **极简 2 栏状态机布局**：左侧按 `01 // NEED DECISION`（`blocked` / `failed`）、`02 // RUNNING (MUTED)`（`queued` / `running` / `reviewing`）、`03 // READY TO ACCEPT`（`done`）与可折叠 `04 // ARCHIVE` 分组，底部常驻非阻塞主控入口 `COORDINATOR`。
- **克制的注意力纪律**：仅在 `blocked` / `failed` 且任务未静音时发送应用内 Toast（同屏最多 2 条）与后台系统原生通知；`done` 与 `running` 严禁弹窗打扰；聚焦任务时自动清除未读告警（Auto-Ack）。
- **状态与执行解耦**：SQLite `append-only` 事件流作为唯一事实源，配合 `tasks` / `checkpoints` / `review_comments` 物化投影；支持重启崩溃恢复（`crash_recovered`）与单实例 Live 数据库文件锁（Unix）。
- **1:1 Git Worktree 与安全回收**：默认独立 Worktree 隔离执行，支持 Shadow Git Tree Checkpoint（不污染 `git log` 与 `.git/index`）、临时索引实时 Diff、行内批注打回与 5 条件安全合并回收。
- **Quota-as-Attention & Vault Guard**：支持磁盘增量上限、单命令超时与连续报错熔断；高危命令、敏感凭证路径、越界写入及自定义规则强制升级为拍板卡。
- **Demo / Live 严格隔离**：默认 `live` 模式，空库启动不注入任何演示数据；`demo` 模式运行在纯内存 SQLite，禁止访问本地仓库、子进程、系统通知与 `localStorage`，且后端拒绝所有 Live 专属 IPC。

---

## 当前能力矩阵（Current Capability Matrix）

状态图例：
- **已实现并验证**：代码已落地，并由 Rust 单元/集成/故障测试或 Playwright UI E2E 覆盖。
- **实验性 · 平台受限**：功能已实现，但依赖特定平台或处于实验阶段。
- **暂未支持 · 非目标**：当前明确不做或尚未接入。

### 1. 运行模式与数据隔离

| 能力 | 状态 | 说明 |
| :--- | :--- | :--- |
| Live 模式（默认） | 已实现并验证 | 使用磁盘 SQLite（WAL），启动时执行 schema 迁移与中断任务恢复；禁止打开含 `seeded_v1` 演示标记的旧库。 |
| Demo 模式（`KERB_MODE=demo`） | 已实现并验证 | 纯内存 SQLite，仅在内存模拟 4 个演示任务；禁止写入全局设置/项目指令、禁止创建 Worktree/子进程、禁止系统通知与主题持久化；所有 Live IPC 返回 `Demo` 错误。 |
| 单实例 Live 数据库锁 | 已实现并验证（Unix） | 启动时对 `<db>.lock` 加排他锁，防止第二个进程误将活跃任务标记为重启中断；非 Unix 平台暂未实现。 |
| 崩溃重启恢复 | 已实现并验证 | App 重启后自动扫描 `queued` / `running` / `reviewing` 任务并写入 `crash_recovered` 转为 `failed`（待恢复），保留终态任务不变。 |

### 2. Agent 适配器对比

| 维度 | `opencode` (`opencode acp`) | `claude_code` (`claude -p stream-json`) | `codex` (`codex app-server --stdio`) |
| :--- | :--- | :--- | :--- |
| 协议格式 | 已实现并验证（JSON-RPC 2.0 NDJSON） | 已实现并验证（`stream-json`） | 已实现并验证（JSON-RPC 2.0） |
| 会话续跑锚点 | `session/load`（`session_id`） | `--resume <session_id>` | `thread/resume` |
| 原生权限回调 | 支持 `session/request_permission` | 无执行前回调（流中观测命中后尝试中止，提示“已尝试中止，操作可能已执行，请先核对结果”） | 支持执行前 `item/commandExecution/requestApproval` 与 `item/fileChange/requestApproval`（只读沙盒 + 人工审批） |
| Vault Guard 拦截与持久化授权 | 已实现并验证（在线 `once` 仅绑定当前 oneshot 请求，不落盘重放；仅 `task_session` 持久化） | 已实现并验证（命中后中止，仅 `task_session` 持久化） | 已实现并验证（执行前审批拦截，在线 `once` 仅绑定当前 oneshot 请求，不落盘重放） |
| 取消信号与进程组回收 | `session/cancel` + 进程组 kill（Unix） | `SIGINT` → 2s 后 `SIGKILL` 进程组（Unix） | 进程组 kill（Unix） |
| 超时 / 磁盘增量 / 连续报错熔断 | 已实现并验证 | 已实现并验证 | 已实现并验证 |
| Shadow Checkpoint（回合前/后） | 已实现并验证 | 已实现并验证 | 已实现并验证 |
| `RuntimeManager` 错误与 Panic 兜底 | 已实现并验证（RAII 清理 + 异常不丢失、不重复） | 已实现并验证 | 已实现并验证 |

### 3. 工作区与 Git 能力

| 能力 | 状态 | 说明 |
| :--- | :--- | :--- |
| 1:1 独立 Git Worktree 隔离 | 已实现并验证 | 按任务创建 `kerb/<slug>` 分支，同一 `cwd` 并发启动会被拒绝且不干扰活跃任务。 |
| `direct` 单任务直连模式 | 已实现并验证 | 仅在单任务且主目录空闲时使用，并行时自动切回独立 Worktree；归档/合并绝不删除主仓库。 |
| 可信 Worktree 初始化程序 | 已实现并验证 | 非 Shell 直接执行；要求仓库与 Worktree 之外的绝对路径可执行文件，120s 超时并在失败时自动回滚。 |
| 实时 Diff（任意任务状态） | 已实现并验证 | 使用临时 `GIT_INDEX_FILE` 计算含未跟踪文件的 diff，不修改 `.git/index`；Shiki 高亮、>2,000 行截断、二进制跳过。 |
| 行内 Diff 批注打回 | 已实现并验证 | 草稿持久化至 SQLite，一键打包回注原任务会话并转为 `reviewing`。 |
| Shadow Checkpoint Diff & 回退 | 已实现并验证 | 写入 `refs/kerb/checkpoints/...`，不产生提交；Diff 与回退均校验 40/64 位十六进制 OID 与安全路径。 |
| 5 条件安全合并与回收 | 已实现并验证 | 校验受管标记、干净工作区、已合入目标分支、无运行进程、未锁定；主仓库脏改动/错分支/运行中任务均安全拒绝。 |
| 合并冲突自动中止与拍板卡 | 已实现并验证 | 冲突时提取文件清单并 `git merge --abort` 保持主分支干净；提供自动 Rebase 或 `keep_manual` 保留 Worktree。 |
| 孤儿 Worktree 扫描与清理 | 已实现并验证 | 仅识别带有效 `kerb-owner.json` 且位于 Worktree 根目录下的孤儿目录，跳过外部/非托管目录与符号链接。 |

### 4. 命令与路径安全

| 能力 | 状态 | 说明 |
| :--- | :--- | :--- |
| Git 执行硬化 | 已实现并验证 | macOS 使用 `/usr/bin/git`；清除全部 `GIT_*` 环境变量；强制 `LC_ALL=C`、`GIT_TERMINAL_PROMPT=0`、`core.hooksPath=/dev/null`、`core.fsmonitor=false`、`commit.gpgSign=false`、`merge.autoStash=false`。 |
| Worktree 所有权校验 | 已实现并验证 | 在 `.git/worktrees/<name>/kerb-owner.json` 校验双向 `gitdir` 指针与仓库归属，防止伪造或越界删除。 |
| 路径穿越与符号链接防护 | 已实现并验证 | 覆盖创建、缓存清理、Checkpoint 恢复、Blob 读取及 Vault Guard 写入检查。 |
| 可执行二进制严格解析 | 已实现并验证 | 用户/环境变量显式覆盖路径必须为存在的绝对路径可执行文件，无效时绝不回退 `PATH`。 |
| 大日志 Blob 沙箱读取 | 已实现并验证 | 仅允许 `blobs_dir` 下非符号链接、无路径分隔符的 `.log` 文件。 |
| Vault Guard 内置与自定义规则 | 已实现并验证 | 拦截高危命令（含选项重排/引号绕过）、敏感凭据路径、越界写入及用户自定义规则。 |
| macOS `sandbox-exec` 写隔离 | 实验性 · 平台受限 | 仅 macOS 可用，默认关闭；开启后在 `/usr/bin/sandbox-exec` 不可用时显式失败而不静默降级。 |

### 5. 主控、存储运维与平台边界

| 能力 | 状态 | 说明 |
| :--- | :--- | :--- |
| 非阻塞 Coordinator 规则快路径 | 已实现并验证 | 支持 `/status` 查进度、多行/分号批量并发派发、模板前缀（`/brief` `/data` `/bug` `/feat` `/refactor` `/test`）。 |
| 可选只读 LLM `/plan` 规划器 | 实验性 · 平台受限 | 仅支持 `claude_code` / `codex`，15s 超时（Unix 进程组强杀）后自动降级为确定性规则拆解；可通过 `KERB_DISABLE_LLM_PLANNER=1` 关闭。 |
| 关键跃迁 3 句摘要器 | 已实现并验证 | 当前为确定性摘要与错误提取（≤3 句 / ≤120 字），未接入独立在线摘要模型。 |
| SQLite 版本迁移与备份 | 已实现并验证 | 基于 `PRAGMA user_version` 原子迁移（当前 v6，含 FTS5 个人记忆 `search_id` 映射与 `project_sql_guards` 项目级 SQL 守卫），升级前自动生成 `*.bak-v<N>` 备份。 |
| >64KB 大日志外置与冷数据压缩 | 已实现并验证 | 超大 payload 自动落盘至 `KERB_BLOBS_DIR` 并记录 `blob_offloaded`；支持压缩 30 天前已合并/归档任务的工具明细。 |
| CI 自动化验证 | 已实现并验证 | `.github/workflows/ci.yml` 在 `macos-latest` 上执行 `pnpm build`、`cargo fmt`、`cargo clippy -D warnings`、`cargo build --bins`、`cargo test` 与 Playwright Chromium UI E2E。 |
| Linux / Windows 支持 | 暂未支持 · 非目标 | 目前仅在 macOS 完整验证；Windows 暂未实现单实例锁、进程组信号回收与 `sandbox-exec`。 |
| 云端同步 / 多人协作 / 内置 PTY / 自动更新签名 | 暂未支持 · 非目标 | 按产品定位刻意排除，详见 [`docs/PRD.md`](docs/PRD.md)。 |

---

## 快速开始

### 环境要求

- **Node.js** 22+ 与 **pnpm** 10+
- **Rust** stable toolchain（含 `rustfmt`、`clippy`）
- **Git**
- 可选（Live 模式执行真实任务所需）：`opencode` / `claude` / `codex` CLI
- 可选（运行 UI E2E 所需）：Python 3.9+ 与 `playwright`（`tests/requirements.txt`）

### 安装与启动

```bash
pnpm install

# Live 模式（默认，磁盘 SQLite WAL，空库启动）
pnpm tauri:dev

# Demo 模式（纯内存演示，不访问本地仓库或 CLI）
pnpm tauri:dev:demo
```

### 常用环境变量

| 变量 | 说明 | 默认值 |
| :--- | :--- | :--- |
| `KERB_MODE` | `live` 或 `demo`（其它值拒绝启动） | `live` |
| `KERB_DB_PATH` | Live 模式 SQLite 文件路径 | 应用数据目录下的 `kerb-live.db` |
| `KERB_WORKTREE_ROOT` | 托管 Worktree 根目录 | `~/.kerb/worktrees` |
| `KERB_BLOBS_DIR` | 外置大日志目录 | `~/.kerb/blobs` |
| `KERB_OPENCODE_BIN` | 显式覆盖 `opencode` 可执行文件绝对路径 | 自动探测 |
| `KERB_CLAUDE_BIN` | 显式覆盖 `claude` 可执行文件绝对路径 | 自动探测 |
| `KERB_CODEX_BIN` | 显式覆盖 `codex` 可执行文件绝对路径 | 自动探测 |
| `KERB_DISABLE_LLM_PLANNER` | 设为任意值可禁用只读 LLM `/plan` 规划器 | 未设置 |

### 本地验证与测试

```bash
# 1. 前端类型检查与生产构建
pnpm build

# 2. Rust 格式检查、静态检查、编译与全量测试（含 mock_cli_matrix 与 runtime_faults）
cd src-tauri
cargo fmt --all --check
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked --bins
cargo test --locked --no-fail-fast

# 3. 浏览器 UI 端到端测试（Solid dist + ui_bridge + 真实命令与 SQLite）
cd ..
python3 -m pip install -r tests/requirements.txt
python3 -m playwright install --only-shell chromium
pnpm test:e2e
```

---

## 目录结构

```text
.
├── src/                    # SolidJS + TypeScript 前端（2 栏控制台、Diff 抽屉、弹窗、Store）
├── src-tauri/
│   ├── src/
│   │   ├── adapters/       # AgentAdapter trait、opencode_acp、claude_code、codex、process、runtime
│   │   ├── attention/      # 注意力路由与 Toast 纪律过滤
│   │   ├── commands/       # Tauri IPC 薄封装层（Live/Demo 门禁）
│   │   ├── coordinator/    # 非阻塞主控调度、任务模板、确定性摘要器
│   │   ├── event_hub/      # 广播总线与后台系统原生通知
│   │   ├── protocol/       # 核心协议类型与 UUIDv7
│   │   ├── quota/          # 磁盘/超时/连续报错熔断与缓存清理
│   │   ├── security/       # Vault Guard 与缓存/sandbox-exec 封装
│   │   ├── store/          # SQLite WAL EventStore、迁移、Blob 外置与 Demo 种子
│   │   └── worktree/       # Git Worktree 生命周期、Shadow Checkpoint、5 条件回收
│   ├── examples/ui_bridge.rs   # UI E2E 用的无监听 IPC 桥接器
│   └── tests/              # mock_cli_matrix.rs 与 runtime_faults.rs 集成/故障测试
├── tests/ui_e2e.py         # Playwright 端到端 UI + Rust IPC 测试
├── integrations/           # 第三方 Agent 宿主的接入插件
├── docs/                   # 产品与设计文档
├── .github/                # CI 工作流、Issue 与 PR 模板
└── CONTRIBUTING.md · SECURITY.md · LICENSE
```

## 相关文档

- [`docs/PRD.md`](docs/PRD.md) — 产品定位、状态机、注意力纪律与核心设计
- [`docs/DEV_ROADMAP_V2.md`](docs/DEV_ROADMAP_V2.md) — M4–M7 演进路线与协议规范
- [`docs/UI_DESIGN.md`](docs/UI_DESIGN.md) — 界面视觉与交互设计规范
- [`docs/ade.md`](docs/ade.md) — 初版设计总结
- [`docs/INTERACTION_REDESIGN_BLACKBOX.md`](docs/INTERACTION_REDESIGN_BLACKBOX.md) — 单卡交互重设计
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — 本地验证命令与提交约定
- [`SECURITY.md`](SECURITY.md) — 漏洞上报方式

---

## 致谢与参考

Kerb 的设计参考过多个同类的开源项目，其中影响最大的是
[OpenCode](https://github.com/anomalyco/opencode)、[T3 Code](https://github.com/pingdotgg/t3code)、
[Paseo](https://github.com/getpaseo/paseo)、[Herdr](https://github.com/herdrdev/herdr) 与
[Orca](https://github.com/stablyai/orca)。它们各自的状态机、事件流、Worktree 安全回收与注意力路由
思路为本项目提供了重要启发；具体实现均为 Kerb 自行编写。

---

## License

[MIT](LICENSE)

# Kerb 小队协作与注意力管理｜需求与讨论纪要

> **核心问题**　能否把任务交给自己信得过的小队，用 Kerb 保留自己的操作习惯和工程边界，平时只在需要拍板或验收时回来？

## 1. 从 Alma 到 Kerb，想保留什么？

| 讨论起点 | 期待中的 Kerb 体验 |
| --- | --- |
| 对 Alma 军团小队交付质量的认可 | 一次委托、一份经过审查的完整成果 |
| 对 Alma 功能繁杂的感受 | 一个安静的主界面，按需展开的进度、过程与对话 |
| 对自研调度效果的疑虑，尤其是任务误拆、多个 Agent 各干各的 | 对成熟分工和审查机制的直接复用，更少的人工传话与自研维护 |
| 个人习惯与工程边界 | 熟悉的快捷键、项目规则、权限拍板、Diff 批注、打回与最终合入权 |

**产品取舍**　如果现成工具能交付满意的结果，Kerb 自己还需要维护多少调度逻辑？哪些精力更值得放在[注意力管理](./PRD.md#L9)和 [Focus Deck 交互](./UI_DESIGN.md#L9)上？

## 2. “各干各的”可能从哪里开始？

以“修复重复派发并补回归测试”为例，若两名队员从同一个旧版本分别开工，写测试的人怎样才能拿到另一边刚完成的修复？

| 讨论中的输入样例 | Kerb 本地规则的离线输出 | 潜在影响 |
| --- | --- | --- |
| `/bug 修复重复派发，补回归测试` 与仅改用分号的写法 | 逗号版 1 项，分号版 2 项 | 修复与验证分离，两边的代码版本不一致 |
| 首行“不改协议”的要求，随后三条编号步骤 | 3 个步骤片段，缺少原始首行 | 跨步骤约束的遗漏 |
| `/plan` 下的事件定义、调用方、文档、前端测试、后端测试 | 规则回退预览 4 项，缺少末项 | 计划与验收范围不完整 |

离线样例范围　Kerb `d32dfb9` 的 [输入分类](../src-tauri/src/coordinator/mod.rs#L570) 与 [规则回退切分](../src-tauri/src/coordinator/mod.rs#L141)

**尚待区分的原因**　实际任务中的质量差距，更多来自最初的拆分、队员间的上下文交接，还是最后缺少一次针对完整改动的审查？

## 3. 成熟工具各自有哪些可复用的部分？

| 讨论对象 | 文档与源码中的信息 | 与需求相关的关注点 |
| --- | --- | --- |
| [Alma Legion（军团）](https://alma.now/docs/zh/features/legion) | 固定小队、常备规则、验收命令，接力、钳形、竞速、掩护四种队形 | 原有小队的质量、协作顺序与审查打回 |
| [Alma Lead（统筹）](https://alma.now/docs/zh/features/lead) | 主对话、任务委派、队员回报与补证追问 | 多个会话之间的协调与结果汇总 |
| [herdr](https://herdr.dev/tui/docs/agent-automation/) | 终端会话托管、Agent 启动、输入、状态观察与等待 | 后台运行、哪里需要输入、如何回到现场 |
| [Lody](https://lody.ai/docs/agent-collaboration/) | 多 Agent 工作台、角色配置、父子会话、完成回执与跨机器委托 | 多个执行器的统一管理，与 Kerb 现有工作台的重叠 |
| [Dim](https://github.com/arcships/dim/blob/a9971c339f195eabd260bade93f76e6f234cc686/docs/requirements/sessions-and-branches.md#L82-L87) | Leader 与成员、独立上下文、工具范围、异步汇报与审批转交 | 同一任务内部的团队协作，以及成员的权限边界 |

**关于小队质量**　[Legion 轻量模板](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/docs/legion.md#L56-L72)中的指挥官、一名工程师和一名审查官，能否保留原来最满意的体验？哪些任务还值得增加开工前的代码调查或多人的并行实现？

**开源范围线索**　[Alma · MIT](https://github.com/yetone/alma/blob/main/LICENSE) · [Dim · MIT](https://github.com/arcships/dim/blob/main/LICENSE) · [herdr · Apache 2.0](https://github.com/herdrdev/herdr/blob/master/LICENSE) · [Lody · Apache 2.0](https://github.com/LodyAI/Lody/blob/main/LICENSE)

若希望只在本机运行，[Lody 的 CLI 与本地桌面端](https://lody.ai/blog/lody-is-now-open-source/)能覆盖哪些需求，哪些协作能力还涉及托管服务？

### 3.1 取 Legion 而不取 Lody，差别在哪？

**两者代码管的事不同**　Lody 也有编排代码（[`apps/cli/src/orchestration/`](https://github.com/LodyAI/Lody/tree/757780fcc2c99466645f9269fd38954b159f71f4/apps/cli/src/orchestration)，顶层约 167 KB 源码、214 KB 测试，另有 `inbox/`、`platform/` 两个子目录），不能说它只有工作台。差别在于管的是什么：

| | Lody 的编排代码 | Legion 的代码 |
| --- | --- | --- |
| 是什么 | 结果收件箱与对账协调器：[README](https://github.com/LodyAI/Lody/blob/757780fcc2c99466645f9269fd38954b159f71f4/apps/cli/src/orchestration/README.md#L1) 标题即 *Reconciliation feedback*，讲 `fs.watch`、SQLite WAL 连接寿命、[批量领取](https://github.com/LodyAI/Lody/blob/757780fcc2c99466645f9269fd38954b159f71f4/apps/cli/src/orchestration/README.md#L126-L143)、水位、人类输入抢占、unknown 不回退 | 编队状态机：指挥官简报、计划确认、派员拦截、验收命令、复盘、停止 |
| 回答的问题 | 协调模型什么时候醒、醒来一次拿到哪几份结果 | 谁带队、谁审查、什么时候算干完 |
| 分工与审查纪律在哪 | 在提示词里。[协作文档](https://lody.ai/docs/agent-collaboration/)原话：例子是 illustrative prompts，不是 benchmark。写死在代码里的只有 PR 自动交付（[修复次数与版本](https://github.com/LodyAI/Lody/blob/757780fcc2c99466645f9269fd38954b159f71f4/apps/cli/src/automations/policies/delivery.ts#L462-L506)、[动作前复核](https://github.com/LodyAI/Lody/blob/757780fcc2c99466645f9269fd38954b159f71f4/apps/cli/src/automations/policies/delivery.ts#L1121-L1164)），针对 PR，不针对小队 | 在代码里，见 4.3 的三条拦截 |
| 可嵌形状 | 有 [coordinator-ports.ts](https://github.com/LodyAI/Lody/blob/757780fcc2c99466645f9269fd38954b159f71f4/apps/cli/src/orchestration/coordinator-ports.ts) 一道缝，主体绑在 Lody 自己的会话运行时（Turn ID、`pauseInbox`、新旧 CLI 的 cancel 兼容）、MCP 工具面、机器级 SQLite 存储与 Mirror 投影 | `legion.New(Options{File, Host, AskLLM})`，见 4.4 |

**为什么取 Legion**

- **缺的是带队，不是送信。** 第 2 节的三个症状有一个共同的解法：任务之上要有一个拿着完整需求的人。Lody 有协调者模式（一个 agent 建会话、发指令、读进度、追问、`@` 引用），带队的能力它有；审几轮、谁先谁后、一人一个 worktree、未确认计划不许派人，这些纪律它不管。
- **完成的定义。** [Lody #5542](https://github.com/LodyAI/Lody/issues/5542)：子任务被打断，父任务可能先拿到错误的最终结果。Legion 的复盘跑验收命令、`Changes` 报告未落地的文件与分支，把“跑完了”和“可以合”分开。
- **嵌入会多出第三个事实源。** Kerb 已有 SQLite 事件流与 EventHub；Lody 的编排自带 WAL 存储与文件监听，且是机器级的。
- **已有判断。** [refs/lody-dim.md](../refs/lody-dim.md#L200-L208) 把“Lody 的多端同步、共享会话和完整工作台”列为暂缓，重新评估条件是“自用记录表明大量阻塞时间来自人离开电脑”，目前未触发。

**Lody 值得取的四条设计，不必嵌它**　[refs/lody-dim.md 第二轮](../refs/lody-dim.md#L47-L77)已拆到 Kerb 的具体文件：

| Lody 的做法 | 落到哪 |
| --- | --- |
| 批量领取、人类输入优先于自动输入 | 限制 lead 的唤醒次数即模型调用成本；4.4 宿主表的 `Tell`、`LeadStatus`、`Changed` 按此实现，对应[主控等待](../src-tauri/src/harness/lead_bridge.rs#L255-L296) |
| 动作前复核版本 | [P0-A](../refs/lody-dim.md#L151-L168) 验收绑定具体内容，与选谁无关，必须做 |
| 中途换 Agent 的交接简报 | 对应 4.4 `CreateThread` 要补的父子关系，及 `retry`、`reload` 场景 |
| 回执与 unknown 状态 | 中止后旧回合不能复活 |

**一句话**　Lody 给的是一个能带队的协调者和一套送信规矩，小队本身要每次用提示词现写；Legion 自带小队。这也是前者只能整个用、后者能嵌的原因。

**核对范围**　Lody `757780f` 的 orchestration 目录与 README、官方协作文档与开源公告、`refs/lody-dim.md`；未通读 Lody 其余源码，未安装运行。

## 4. 能否脱离 Alma，直接复用 Legion 小队？

**最想验证的情形**　如果 Mac 上没有安装 Alma，也不连接任何 Alma 后台，能否在 Kerb 里把需求交给原来那支小队，让它自己拆任务、派人、审查、打回，再交给我一份可验收的改动？

### 4.1 “脱离”到哪一步，“复用”到哪一层？

| 使用情形 | 可查的入口或源码 | 还要弄清什么？ |
| --- | --- | --- |
| 只用 Kerb 界面，保留本机 Alma 后台 | [军团接口](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/docs/legion.md#L146-L156)与 [CLI 的服务地址](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/bin/alma#L13) | 关闭窗口和退出应用后，原小队各能继续做什么？计划确认、工具审批和验收能否全程留在 Kerb？ |
| 不装 Alma 桌面端，另跑 Alma Server | [官方文档中的 Linux 独立部署与工具审批](https://alma.now/docs/zh/guide/server) | 无桌面环境下，军团接口、Lead 和 herdr 能否一起工作？不用网页或手机时，谁接收审批？是否符合只用一台 Mac 的习惯？ |
| 不启动、不连接 Alma，直接调用现成的 Legion | [Alma 的打包脚本](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/package.json#L38-L48)、[军团各组件入口](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/docs/legion.md#L16-L28) | 是否另有能单独安装、有版本说明的 Legion 程序或 SDK？指定项目和本机 Agent 后能否直接带队？运行中还会调用 `alma` 命令或访问 Alma 服务吗？ |
| 不依赖 Alma 服务，取用 Legion 服务源码 | [TypeScript 的 LegionHost](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/legion.ts#L104-L147)与 [Go 的服务注册和回调](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/server/g160_legiongo.go#L36-L112) | Kerb 能否补上项目、会话、派员、回报和停止这些接口？需要改多少上游代码？今后谁跟进版本变化？ |
| 仅取编队规则与指挥官简报 | [模板与验收命令](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/core.ts#L390-L425)、[指挥官简报](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/core.ts#L590-L618) | 谁根据真实代码拆任务、等队友交接、把失败发回原负责人？这样还能省下多少自研调度工作？ |

### 4.2 换掉 Alma 指挥官之后，谁在带队？

- **换模型与换后台**　若让 Codex 或 Claude [通过 herdr 担任指挥官](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/legion/ops.go#L215-L232)，后续的 `StartLead`、`LeadSpawn` 和 `LeadSend` 由谁提供？单用 herdr 能覆盖其中哪些动作？
- **只带走 Skill 呢？**　若把 [Legion 的带队指令](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/skills/bundled/legion/SKILL.md#L49-L66)和 [Lead 的审查要求](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/skills/bundled/lead/SKILL.md#L83-L93)交给现有 Agent，哪些分工、核对证据和打回习惯可以沿用？[指挥官简报](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/legion/core.go#L983-L1007)里的 `alma legion plan`、`alma legion spawn`、`alma lead send`、`alma legion debrief` 又由谁执行？
- **两种派员命令**　[军团说明](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/docs/legion.md#L12-L14)里的 `alma lead spawn` 和 [Legion Skill](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/skills/bundled/legion/SKILL.md#L57-L59) 里的 `alma legion spawn` 有什么差别？若直接派员，能否保留原队员配置、计划确认和重复开工检查？
- **接到 Kerb 的 Harness**　现有 [Lead Bridge](../src-tauri/src/harness/lead_bridge.rs#L371-L386) 的 `spawn / status / wait / steer / diff` 能接住哪些动作？队员代号、会话和任务如何对应？发生重试时，谁有权再派一次？
- **长期复用**　若需要带走源码，[Go 的 internal 导入限制](https://pkg.go.dev/cmd/go#hdr-Internal_Directories)、[上游许可](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/LICENSE)和第三方依赖各涉及哪些维护工作？能否在上游升级后继续使用原来的小队配置与记录？

### 4.3 不启动 Alma，离线样例能验证到哪一步？

样例范围　Alma `b2aafd7` 的 TypeScript 源码，临时目录与模拟数据，无 Alma 后台、真实 Agent 或模型调用

| 离线操作 | 本轮观察 | 还缺哪一层验证？ |
| --- | --- | --- |
| 模拟前后端两个目录，分别调用三种编队模板 | `light` 3 席、`standard` 5 席、`assault` 5 席，默认指挥官 `alma`，两条待执行的验收命令 | 换成真实仓库后，谁判断前后依赖、提出分工并执行验收命令？ |
| 按[模拟宿主样例](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/legion.test.ts#L357-L390)构造小队，人工填入修复、审查两轮计划 | 三种拦截记录（同队重复出动、确认前派工程师、工程师重复开工），移除 [`leadSpawn` 回调](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/legion.ts#L1206-L1224) 时的 `LegionError(503)` | 接入真实执行器后，指挥官能否自主制定计划、派员和追问审查结果？ |
| 恢复模拟回调，模拟队员求助，同一进程内用[原记录](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/legion.ts#L209-L247)重建服务实例 | 重载后的两轮计划、一条未答问题、发给原模拟队员的答复 | 后台进程真正退出后，能否找回原会话、确认队员是否仍在写入并继续返工？ |

本轮未覆盖　独立发行包安装、Go 版运行、真实小队交付、系统权限、全队停止与 Git 合入

### 4.4 把 Legion 镶嵌进 Kerb，要守哪些约束？

**方向**　不再区分“接 Alma 后台”与“只取编队规则”。Legion 本就按可换宿主设计，Kerb 做它的第四个宿主，嵌进来的是编队与带队逻辑本身，不是对 Alma 服务的调用。Go 版入口是 [`legion.New(legion.Options{…})`](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/server/g160_legiongo.go#L49-L55)：上游把 `leads`、`herdrRT`、`herdrSvc`、`legion` 并排放着，`Host` 表直接填 Server 自己的方法，[注册前提](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/server/g160_legiongo.go#L39)只是前三者都在。[TS 版](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/legion.ts#L104-L147)没有 stop、watch、service，[两个切换开关](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/server/g160_legiongo.go#L32-L33)也指向 Go 版，以 Go 版为准。

**约束一：宿主表**　[`Host`](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/legion/service.go#L74-L107)是 23 个函数的表，注释原话 “A nil func is a method the host lacks”。[`Options`](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/legion/service.go#L110-L124)另要 `File`（存储文件）、`Kill`、`Git`、`AskLLM`（把自然语言目标解析成宿主可验证的检查）和三个计时项。Kerb 已有对应物 19 项（其中 2 项要补一小块），要新写 3 项，单机用不上 1 项：

| `Host` 函数 | Kerb 对应物 | 状态 |
| --- | --- | --- |
| `Project` · `ProjectAt` · `ProjectForFolder` | `EventStore` 的 projects 表 | 已有 |
| `InstalledAgents` | opencode · claude_code · codex · cursor · pi_cli 五个 adapter | 已有 |
| `Computers` | 单机：一个常量 | 已有 |
| `CreateThread` · `SendAlma` · `Tell` · `StartLead` · `LeadState` | lead 会话即一个父任务；发消息走 [resume / steer](../src-tauri/src/harness/lead_bridge.rs#L315-L328) | 已有，缺父子关系 |
| `StartHerdr` | [dispatch_plan_items_with_adapter](../src-tauri/src/harness/lead_bridge.rs#L231) | 已有 |
| `LeadStatus` · `LeadSpawn` · `LeadSend` | Lead Bridge 的 [`status` / `spawn` / `steer`](../src-tauri/src/harness/lead_bridge.rs#L377-L386) | 已有，`status` 要按父任务过滤 |
| `Changed` · `Notify` · `Changes` | `EventHub` · `attention` 模块 · [collect_worktree_diff](../src-tauri/src/harness/lead_bridge.rs#L340) | 已有 |
| `CostOf` · `LocalBase` | `quota` 模块 | 部分：花费统计、CPU 与内存要补 |
| `StopTurn` · `HoldLead` · `LetLeadGo` | 无 | 新写，对应第 6 节“暂停与停写” |
| `RemoteBase` | 单机不做 | 留 nil |

`AskLLM` 可复用 coordinator 的[只读 LLM 规划调用](../src-tauri/src/coordinator/mod.rs#L262)。另有两处待量：[service.go](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/legion/service.go#L29-L30)引用了 `internal/autopilot` 与 `internal/jsonx`，缠绕多深未知；Lead Bridge 的 `diff` 只回文件清单与占盘、不回 patch，lead 审整体 diff 的通路另算。

**约束二：语言**　Legion 是 Go，Kerb 是 Rust，不能作为 crate 引入，只有两种嵌法：

| 做法 | 怎么做 | 代价 |
| --- | --- | --- |
| Go sidecar | 把 `server-go/internal/legion` 连同 `internal/autopilot`、`internal/jsonx` fork 成独立二进制，随 Tauri bundle 发布，`Host` 表经 control.sock 回调 Kerb | 上游逻辑不改，升级即 merge；构建多一条 Go 工具链，多一个进程，Legion 自带的 JSON 文件存储与 SQLite 并存为两个事实源，崩溃恢复要对两边 |
| Rust 移植 | 把 `service.go`、`ops.go`、`core.go`、`battle.go`、`stop.go` 翻成 `src-tauri/src/legion/`，`Host` 变成 trait 直调 store、runtime、hub；简报与模板按固定 commit `include_str!`；把 `legion_test.go`、`stop_test.go`、`watch_test.go` 的用例搬来当对齐测试 | 单进程、单存储、单工具链；代价是移植量，上游改动要人工跟 |

**取舍**　Kerb 的两条底线是 SQLite 为唯一事实源、不引入重运行时，sidecar 两条都破，故以 Rust 移植为落点；若要先量一次真实 Legion 的交付质量，sidecar 可作过渡。Go 版源码约 214 KB（测试另约 98 KB），估 5 到 6 千行，五个核心文件约 184 KB，是整个方案里最大的一块。

**对前面讨论的影响**　“原小队”不必找回：light、standard、assault 在 `core.go` 里由代码生成，嵌进来后跑的就是当初生成那支小队的逻辑。“小队 = 父任务”仍是 `CreateThread`、`StartLead`、`LeadStatus` 的底座；Lead Bridge 的缺口并入这张宿主表。

**待定**　落点直接做 Rust 移植，还是先做 Go sidecar 量一次基线再移植？下一步先把 `b2aafd7` 克隆到 `refs/alma/`，量 `internal/autopilot` 与 legion 的缠绕深度。

## 5. “Alma Legion ＋ Dim”究竟指哪种搭配？

| 候选关系 | 想复用的部分 | 仍待验证的取舍 |
| --- | --- | --- |
| Kerb → 原有 Legion 小队 | 熟悉的队员、队形与审查习惯 | 能否接受 Alma 后台依赖，同时把日常操作留在 Kerb？ |
| Kerb → 独立运行的 Legion（待验证） | 原有小队的带队能力，Kerb 的执行边界 | 如果不引入 Dim，现有 Agent 和 Harness 还缺哪些能力？ |
| Kerb → Legion → Dim 队员 | Legion 的分工与审查，Dim 的单项执行能力 | 只替换一名队员能带来什么收益，如何避免队员内部再次组队？ |
| Kerb → Dim 原生团队 | Dim 的团队委派与结果汇总 | 若不运行 Alma，还需自行补充多少协作逻辑才能达到相近的交付质量？ |
| Kerb → 现有单个 Agent | 完整需求、同一工作区、原会话续做 | 对日常小改，额外的团队协调成本是否值得？ |

**两处容易混淆的接口**

- **接入军团**　[派发与复盘](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/docs/legion.md#L81-L97)、[查询、确认、回答与暂停](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/docs/legion.md#L146-L156)等接口，能否支撑独立的 Kerb 界面？哪些授权还得回到 Alma 完成？
- **接入 Dim**　[Lead 的 `dim` 选项](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/docs/lead.md#L62)、[Legion 内置队员名单](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/core.ts#L10-L16)与[通过 ACP 配置自定义队员的测试](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/alma-cli-legion-acp.test.ts#L39-L58)之间有何区别？若通过 ACP 把 Dim 配成军团队员，任务回报、工具审批和全队停止能否正常传递？

本机联调缺口　Alma CLI 启动目标缺失、命令路径下未找到 `dimcode` 或 `dima`、Legion 与 Dim 组合尚未实测

## 6. 哪些边界想留在 Kerb？

- **派发与返工**　如果小队已经在修改，Kerb 的[验证门禁](../src-tauri/src/harness/verify_gate.rs#L278)又发现测试失败，怎样把结果交回原负责人，避免两边重复派工和消耗预算？
- **提醒与拍板**　能否让正常运行、内部复核和可自行修正的失败保持安静，同时让同一条审批只打扰我一次？
- **原小队与个人习惯**　从[单个队员的导出记录](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/legion/ops.go#L2441-L2467)到整支小队，哪些常备规则、队形、审查经验和未答问题能一起带走？怎样兼顾[现有产品边界](./PRD.md#L18-L23)，让分工留在后台，前台只用一张卡拍板和验收？
- **暂停与停写**　如果 Legion 的[暂停派工与中断当前轮次](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/legion/stop.go#L83-L102)由不同接口处理，点一次停止后，Kerb 如何逐个确认指挥官和队员都已停手？
- **权限与停止**　当成员[继承工作目录](https://github.com/arcships/dim/blob/a9971c339f195eabd260bade93f76e6f234cc686/crates/dim-app-server/src/collaboration.rs#L567-L576)，而[子任务快照](https://github.com/arcships/dim/blob/a9971c339f195eabd260bade93f76e6f234cc686/crates/dim-acp/src/lody.rs#L592)缺少单独取消能力时，Kerb 凭什么判断所有写入都已停止？
- **验收与合入**　当队员各用独立 Worktree 时，[军团复盘执行测试的目录](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/server-go/internal/legion/ops.go#L339-L374)里是否包含所有人的改动？如何核对测试版本与待合入的 Diff？若[简报里的合入指令](https://github.com/yetone/alma/blob/b2aafd75a2482a374f3409ddc002f8de71b5174b/electron/legion/core.ts#L590-L595)与我的审批习惯冲突，谁能在工具执行前拦住合入？

## 7. 哪些对照有助于下一次讨论？

| 同一需求、同一代码基线下的对照 | 观察重点 |
| --- | --- |
| 直接使用原有 Legion 小队 ↔ 通过 Kerb 委托同一支小队 | 首次验收质量、应用切换与人工传话次数 |
| 保留 Alma 后台 ↔ 无 Alma 应用、命令及服务的独立环境 | 实际调用的程序与服务、无法完成的步骤、Kerb 需补写和维护的功能 |
| 原有 Legion 小队 ↔ 仅将一位执行成员换成 Dim | 同一缺陷的发现与修复、可复查的回归证据、额外耗时与费用 |
| 原有 Legion 小队 ↔ Dim 原生团队 ↔ 现有单 Agent | 遗漏的约束、返工轮次、需要人介入的次数 |

**同一道题怎样比？**　能否沿用第 2 节的重复派发问题，尽量固定模型、预算、项目规则和验收命令，特意留一条容易遗漏的回归用例？谁能在我介入前发现遗漏、交回原负责人修复，并在最终代码上重跑测试？中途重启或叫停一次，还需要我手动找回多少上下文？

**留给下一次讨论的问题**　如果交付质量接近，哪种搭配最能让我把事情交出去，直到真正需要我判断时再回来？

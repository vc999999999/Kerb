# 贡献指南

## 环境要求

- **Node.js** 22+ 与 **pnpm** 10+
- **Rust** stable toolchain（含 `rustfmt`、`clippy`）
- **Git**
- 运行 UI E2E 还需要 Python 3.9+ 与 `playwright`（见 `tests/requirements.txt`）

## 本地验证

改动提交前请跑完这三步，CI 做的就是同样的事：

```bash
# 1. 前端类型检查与生产构建
pnpm build

# 2. Rust 格式、静态检查、编译与全量测试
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

第 3 步在只改 Rust 后端时可以跳过；改了 UI 或 IPC 契约请务必跑一遍。

## 提交约定

- 提交信息用 Conventional Commits 前缀：`feat:`、`fix:`、`refactor:`、`docs:`、`test:`、`chore:`。
- 一次提交只做一件事；重构和功能改动分开提交，评审成本会低很多。
- 改动触碰下列区域时，请在 PR 描述里写清风险与回滚方式：
  Git Worktree 生命周期、Shadow Checkpoint、数据库迁移、Vault Guard、IPC 门禁。

## 不要提交的东西

- `dist/`、`src-tauri/target/`、`node_modules/`（已在 `.gitignore`）
- `refs/`：内部参考笔记，不进公开仓库
- `audit-reports/`：本地审计产物（评分与证据日志），不进公开仓库
- 任何凭证、真实 API Key、含个人路径的日志

## 目录

见 [README 的目录结构](README.md#目录结构)。产品与设计文档都在 `docs/`。

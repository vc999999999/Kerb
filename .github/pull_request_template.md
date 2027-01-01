## 改了什么

<!-- 一两句话说明动机与结果 -->

## 验证

- [ ] `pnpm build`（含 `tsc --noEmit`）
- [ ] `cargo fmt --all --check`
- [ ] `cargo clippy --locked --all-targets -- -D warnings`
- [ ] `cargo test --locked --no-fail-fast`
- [ ] `pnpm test:e2e`（改动涉及 UI 或 IPC 时）

## 风险与回滚

<!-- 触碰 Worktree、Checkpoint、迁移或 Vault Guard 时请说明；否则写"无" -->

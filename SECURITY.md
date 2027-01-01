# 安全策略

## 上报漏洞

请**不要**在公开 Issue 里报告安全问题。

优先使用 GitHub 的私有漏洞上报：在仓库的 **Security → Report a vulnerability**
（Private vulnerability reporting）提交，只有维护者能看到。

如果该入口不可用，请开一个 Issue 只说明"需要一条私下联系方式"，不要在 Issue 里
贴出任何漏洞细节、复现步骤或受影响的文件路径。

## 处理预期

- 我们会在收到上报后尽快确认，并告知是否受理。
- 修复会在发布后公开致谢上报者（除非你要求匿名）。
- 涉及本机数据安全的问题（Worktree 误删、凭证泄漏、命令注入）优先级最高。

## 范围

Kerb 是本地优先的桌面应用，会在你的机器上执行 Agent CLI、创建 Git Worktree 并读写
SQLite。以下属于安全范畴：

- Vault Guard 未能拦截的凭证读取或外泄路径
- Worktree / Checkpoint 的越界删除或路径穿越
- 适配器层的命令注入
- IPC 层绕过 Live/Demo 门禁

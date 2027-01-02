//! Git handoff between squad members. Integration never targets the project checkout.

use super::{
    admin_dir, checkpoint, ownership, resolve_commit, run_git, summarize_diff, WorktreeDiffSummary,
};
use std::path::Path;

fn git(wt: &Path, args: &[&str]) -> Result<String, String> {
    run_git(wt, args).map_err(|e| e.to_string())
}

fn head(wt: &Path) -> Result<String, String> {
    // `git -C` otherwise silently discovers an enclosing repository.
    let root = git(wt, &["rev-parse", "--show-toplevel"])?;
    if wt.canonicalize().map_err(|e| e.to_string())? != Path::new(&root) {
        return Err("请选择 Git 工作区根目录".into());
    }
    resolve_commit(wt, "HEAD").map_err(|e| e.to_string())
}

/// Return HEAD and one net patch including commits, staged, unstaged and untracked changes.
pub fn squad_snapshot(wt: &Path, base: &str) -> Result<(String, WorktreeDiffSummary), String> {
    let oid = head(wt)?;
    let baseline = resolve_commit(wt, base).map_err(|e| e.to_string())?;
    let patch = checkpoint::diff_working_tree_against(wt, &baseline).map_err(|e| e.to_string())?;
    Ok((oid, summarize_diff(wt, &patch)))
}

/// Only a clean checkout can be handed off by commit ID alone.
pub fn squad_clean_head(wt: &Path) -> Result<String, String> {
    let oid = head(wt)?;
    let status = git(
        wt,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ],
    )?;
    if !status.is_empty() {
        return Err("工作区存在未提交改动，请先提交再交接".into());
    }
    Ok(oid)
}

/// Fast-forward or merge a pinned engineer commit into the caller's isolated lead checkout.
pub fn squad_integrate(wt: &Path, oid: &str) -> Result<(), String> {
    if !checkpoint::is_valid_oid(oid)
        || !resolve_commit(wt, oid)
            .map_err(|e| e.to_string())?
            .eq_ignore_ascii_case(oid)
    {
        return Err("必须提供完整的工程师提交 ID".into());
    }
    let owner = ownership(wt).ok_or("只能合入 Kerb 管理的独立 Worktree")?;
    let branch = format!("refs/heads/{}", owner.branch);
    let worktrees = git(wt, &["worktree", "list", "--porcelain", "-z"])?;
    if git(wt, &["symbolic-ref", "HEAD"])? != branch
        || worktrees
            .split('\0')
            .filter_map(|field| field.strip_prefix("branch "))
            .filter(|name| *name == branch)
            .count()
            != 1
    {
        return Err("工作区分支与任务不匹配或另有检出".into());
    }

    // A resolved, uncommitted merge may look clean. Never abort somebody else's operation.
    let admin = admin_dir(wt).ok_or("无法验证 Git Worktree")?;
    for marker in [
        "MERGE_HEAD",
        "MERGE_AUTOSTASH",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        if admin.join(marker).try_exists().map_err(|e| e.to_string())? {
            return Err("工作区存在未完成的 Git 操作".into());
        }
    }
    squad_clean_head(wt)?;
    let result = git(
        wt,
        &[
            "-c",
            "user.name=Kerb",
            "-c",
            "user.email=kerb@local",
            "-c",
            "rerere.enabled=false",
            "merge",
            "--ff",
            "--no-edit",
            "--no-squash",
            "--commit",
            "--no-autostash",
            "--no-overwrite-ignore",
            "--",
            oid,
        ],
    );
    if let Err(error) = result {
        if admin
            .join("MERGE_HEAD")
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            git(wt, &["merge", "--abort"])
                .map_err(|abort| format!("合并失败: {error}，自动中止失败: {abort}"))?;
        }
        return Err(format!("合并失败: {error}"));
    }
    Ok(())
}

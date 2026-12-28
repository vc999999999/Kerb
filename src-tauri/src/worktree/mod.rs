//! Git Worktree lifecycle, real unified diff collection, and 5-condition safe recycle check.

pub mod checkpoint;

use crate::protocol::{ChangedFileStat, DiffFileSnapshot, DiffLineItem};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use thiserror::Error;

const MAX_DIFF_LINES_PER_FILE: usize = 2000;

#[derive(Debug, Error)]
pub enum WorktreeError {
    #[error("Git command failed: {0}")]
    Git(String),
    #[error("Merge conflict on files: {}", files.join(", "))]
    MergeConflict { files: Vec<String>, detail: String },
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid repository path: {0}")]
    InvalidRepo(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrphanWorktreeInfo {
    pub path: String,
    pub size_bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoInfo {
    pub root: PathBuf,
    pub name: String,
    pub default_branch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub branch: String,
    pub base_commit: String,
    pub managed_by_kerb: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeDiffSummary {
    pub changed_files: Vec<ChangedFileStat>,
    pub diff_files: Vec<DiffFileSnapshot>,
    pub disk_usage_bytes: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafetyCheckReport {
    pub managed_by_kerb: bool,
    pub clean_working_tree: bool,
    pub merged_or_pushed: bool,
    pub no_running_processes: bool,
    pub not_locked: bool,
}

impl SafetyCheckReport {
    pub fn all_passed(&self) -> bool {
        self.managed_by_kerb
            && self.clean_working_tree
            && self.merged_or_pushed
            && self.no_running_processes
            && self.not_locked
    }
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
}

pub fn default_worktree_root() -> PathBuf {
    if let Ok(custom) = std::env::var("KERB_WORKTREE_ROOT") {
        let p = expand_tilde(&custom);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    expand_tilde("~/.kerb/worktrees")
}

pub fn branch_to_slug(branch: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in branch.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "worktree".to_string()
    } else {
        trimmed.to_string()
    }
}

fn run_git(repo_dir: &Path, args: &[&str]) -> Result<String, WorktreeError> {
    // Force LC_ALL=C (borrowed from herdr) so Git error messages are locale-independent.
    let output = Command::new("git")
        .env("LC_ALL", "C")
        .arg("-C")
        .arg(repo_dir)
        .args(args)
        .output()?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim_end().to_string());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("exit code {:?}", output.status.code())
    };
    Err(WorktreeError::Git(detail))
}

pub fn validate_git_repo(raw_path: &str) -> Result<RepoInfo, WorktreeError> {
    let expanded = expand_tilde(raw_path);
    if !expanded.exists() {
        return Err(WorktreeError::InvalidRepo(format!(
            "路径不存在: {}",
            expanded.display()
        )));
    }
    let root_str = run_git(&expanded, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(root_str);
    let name = root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo")
        .to_string();
    let default_branch = run_git(&root, &["symbolic-ref", "--short", "HEAD"])
        .or_else(|_| run_git(&root, &["rev-parse", "--short", "HEAD"]))
        .unwrap_or_else(|_| "main".to_string());
    Ok(RepoInfo {
        root,
        name,
        default_branch,
    })
}

pub fn create_worktree(
    repo_root: &Path,
    repo_name: &str,
    base_branch: &str,
    branch_name: &str,
    worktree_root: &Path,
) -> Result<WorktreeInfo, WorktreeError> {
    let slug = branch_to_slug(branch_name);
    let wt_path = worktree_root.join(repo_name).join(slug);
    if let Some(parent) = wt_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let wt_str = wt_path.to_string_lossy().to_string();
    run_git(
        repo_root,
        &["worktree", "add", "-b", branch_name, &wt_str, base_branch],
    )?;

    let base_commit =
        run_git(&wt_path, &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|_| "HEAD".to_string());

    Ok(WorktreeInfo {
        path: wt_path,
        branch: branch_name.to_string(),
        base_commit,
        managed_by_kerb: true,
    })
}

/// Creates a worktree and optionally runs a project/global setup hook inside it.
/// Injects `KERB_ROOT_PATH`, `KERB_WORKTREE_PATH`, `KERB_WORKSPACE_NAME`, and
/// `GIT_TERMINAL_PROMPT=0` (prevents credential prompts from hanging unattended setup).
/// Automatically rolls back (removes) the worktree if the setup script exits non-zero.
pub fn create_worktree_with_setup(
    repo_root: &Path,
    repo_name: &str,
    base_branch: &str,
    branch_name: &str,
    worktree_root: &Path,
    setup_command: Option<&str>,
) -> Result<WorktreeInfo, WorktreeError> {
    let wt = create_worktree(repo_root, repo_name, base_branch, branch_name, worktree_root)?;
    let Some(cmd) = setup_command.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(wt);
    };

    let workspace_name = wt
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(repo_name);
    let output = Command::new("bash")
        .args(["-lc", cmd])
        .current_dir(&wt.path)
        .env("KERB_ROOT_PATH", repo_root)
        .env("KERB_WORKTREE_PATH", &wt.path)
        .env("KERB_WORKSPACE_NAME", workspace_name)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output();

    match output {
        Ok(out) if out.status.success() => Ok(wt),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let detail = if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("exit code {:?}", out.status.code())
            };
            let _ = remove_worktree(repo_root, &wt.path, true);
            let _ = run_git(repo_root, &["branch", "-D", branch_name]);
            Err(WorktreeError::Git(format!(
                "Worktree 初始化脚本失败（已自动回滚清理）: {detail}"
            )))
        }
        Err(err) => {
            let _ = remove_worktree(repo_root, &wt.path, true);
            let _ = run_git(repo_root, &["branch", "-D", branch_name]);
            Err(WorktreeError::Git(format!(
                "无法启动 Worktree 初始化脚本（已自动回滚清理）: {err}"
            )))
        }
    }
}

pub fn collect_worktree_diff(worktree_path: &Path) -> Result<WorktreeDiffSummary, WorktreeError> {
    let mut diff_files = Vec::new();
    let mut changed_files = Vec::new();

    // Fast path (Section 7.1): isolated temporary GIT_INDEX_FILE captures both tracked
    // changes and untracked files in one pass without ever touching the real `.git/index`.
    if let Ok(unified) = checkpoint::diff_working_tree_via_temp_index(worktree_path) {
        if !unified.is_empty() {
            for snap in parse_unified_diff(&unified) {
                changed_files.push(ChangedFileStat {
                    path: snap.path.clone(),
                    added: snap.added,
                    deleted: snap.deleted,
                });
                diff_files.push(snap);
            }
        }
        let disk_usage_bytes = estimate_dir_bytes(worktree_path, 6);
        return Ok(WorktreeDiffSummary {
            changed_files,
            diff_files,
            disk_usage_bytes,
        });
    }

    // Fallback for unborn repositories with no HEAD yet
    // 1. Tracked file changes vs HEAD
    let unified = run_git(worktree_path, &["diff", "HEAD", "--unified=3", "--no-color"])
        .unwrap_or_default();
    if !unified.is_empty() {
        for snap in parse_unified_diff(&unified) {
            changed_files.push(ChangedFileStat {
                path: snap.path.clone(),
                added: snap.added,
                deleted: snap.deleted,
            });
            diff_files.push(snap);
        }
    }

    // 2. Untracked new files
    let untracked =
        run_git(worktree_path, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
    for rel in untracked.lines().map(str::trim).filter(|s| !s.is_empty()) {
        if changed_files.iter().any(|c| c.path == rel) {
            continue;
        }
        let full = worktree_path.join(rel);
        let Ok(raw_bytes) = std::fs::read(&full) else {
            changed_files.push(ChangedFileStat {
                path: rel.to_string(),
                added: 0,
                deleted: 0,
            });
            continue;
        };
        if raw_bytes.contains(&0u8) {
            changed_files.push(ChangedFileStat {
                path: rel.to_string(),
                added: 0,
                deleted: 0,
            });
            diff_files.push(DiffFileSnapshot {
                path: rel.to_string(),
                added: 0,
                deleted: 0,
                lines: Vec::new(),
                truncated: false,
                omitted_lines: 0,
                is_binary: true,
            });
            continue;
        }
        let Ok(content) = String::from_utf8(raw_bytes) else {
            changed_files.push(ChangedFileStat {
                path: rel.to_string(),
                added: 0,
                deleted: 0,
            });
            diff_files.push(DiffFileSnapshot {
                path: rel.to_string(),
                added: 0,
                deleted: 0,
                lines: Vec::new(),
                truncated: false,
                omitted_lines: 0,
                is_binary: true,
            });
            continue;
        };
        let mut lines = Vec::new();
        let mut added = 0i64;
        let mut truncated = false;
        let mut omitted_lines = 0usize;
        for (idx, line) in content.lines().enumerate() {
            added += 1;
            if lines.len() < MAX_DIFF_LINES_PER_FILE {
                lines.push(DiffLineItem {
                    num: (idx + 1) as i64,
                    kind: "add".to_string(),
                    text: format!("+{}", line),
                });
            } else {
                truncated = true;
                omitted_lines += 1;
            }
        }
        changed_files.push(ChangedFileStat {
            path: rel.to_string(),
            added,
            deleted: 0,
        });
        diff_files.push(DiffFileSnapshot {
            path: rel.to_string(),
            added,
            deleted: 0,
            lines,
            truncated,
            omitted_lines,
            is_binary: false,
        });
    }

    let disk_usage_bytes = estimate_dir_bytes(worktree_path, 6);
    Ok(WorktreeDiffSummary {
        changed_files,
        diff_files,
        disk_usage_bytes,
    })
}

pub(crate) fn parse_unified_diff(raw: &str) -> Vec<DiffFileSnapshot> {
    let mut files: Vec<DiffFileSnapshot> = Vec::new();
    let mut current: Option<DiffFileSnapshot> = None;
    let mut new_line_num: i64 = 0;

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(finished) = current.take() {
                files.push(finished);
            }
            let path = rest
                .split(" b/")
                .nth(1)
                .unwrap_or(rest)
                .trim()
                .to_string();
            current = Some(DiffFileSnapshot {
                path,
                added: 0,
                deleted: 0,
                lines: Vec::new(),
                truncated: false,
                omitted_lines: 0,
                is_binary: false,
            });
            new_line_num = 0;
            continue;
        }

        let Some(snap) = current.as_mut() else {
            continue;
        };

        if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            snap.is_binary = true;
            continue;
        }
        if let Some(p) = line.strip_prefix("+++ b/") {
            snap.path = p.trim().to_string();
            continue;
        }
        if line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("index ")
            || line.starts_with("new file mode")
            || line.starts_with("deleted file mode")
        {
            continue;
        }

        if line.starts_with("@@") {
            if let Some(plus_part) = line.split('+').nth(1) {
                let num_str: String = plus_part
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(n) = num_str.parse::<i64>() {
                    new_line_num = n;
                }
            }
            if snap.lines.len() < MAX_DIFF_LINES_PER_FILE {
                snap.lines.push(DiffLineItem {
                    num: new_line_num,
                    kind: "hunk".to_string(),
                    text: line.to_string(),
                });
            }
            continue;
        }

        if line.starts_with('+') {
            snap.added += 1;
            if snap.lines.len() < MAX_DIFF_LINES_PER_FILE {
                snap.lines.push(DiffLineItem {
                    num: new_line_num,
                    kind: "add".to_string(),
                    text: line.to_string(),
                });
            } else {
                snap.truncated = true;
                snap.omitted_lines += 1;
            }
            new_line_num += 1;
        } else if line.starts_with('-') {
            snap.deleted += 1;
            if snap.lines.len() < MAX_DIFF_LINES_PER_FILE {
                snap.lines.push(DiffLineItem {
                    num: new_line_num,
                    kind: "del".to_string(),
                    text: line.to_string(),
                });
            } else {
                snap.truncated = true;
                snap.omitted_lines += 1;
            }
        } else if line.starts_with(' ') {
            if snap.lines.len() < MAX_DIFF_LINES_PER_FILE {
                snap.lines.push(DiffLineItem {
                    num: new_line_num,
                    kind: "ctx".to_string(),
                    text: line.to_string(),
                });
            } else {
                snap.truncated = true;
                snap.omitted_lines += 1;
            }
            new_line_num += 1;
        }
    }

    if let Some(finished) = current {
        files.push(finished);
    }
    files
}

/// Lightweight directory size estimate (skips heavy `.git` internals).
pub fn estimate_dir_bytes(root: &Path, max_depth: usize) -> i64 {
    fn walk(dir: &Path, depth: usize, max_depth: usize) -> i64 {
        if depth > max_depth {
            return 0;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut total = 0i64;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name == ".git" {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() {
                total += meta.len() as i64;
            } else if meta.is_dir() {
                total += walk(&entry.path(), depth + 1, max_depth);
            }
        }
        total
    }
    walk(root, 0, max_depth)
}

pub fn check_merge_safety(
    repo_root: &Path,
    worktree_path: &Path,
    branch_name: &str,
    default_branch: &str,
    has_running_process: bool,
) -> SafetyCheckReport {
    let wt_root = default_worktree_root();
    let canonical_wt =
        std::fs::canonicalize(worktree_path).unwrap_or_else(|_| worktree_path.to_path_buf());
    let canonical_root = std::fs::canonicalize(&wt_root).unwrap_or(wt_root);
    let managed_by_kerb = canonical_wt.starts_with(&canonical_root)
        || worktree_path.to_string_lossy().contains("/kerb/");

    let clean_working_tree = run_git(worktree_path, &["status", "--porcelain"])
        .map(|out| out.is_empty())
        .unwrap_or(false);

    let merged_or_pushed = run_git(
        repo_root,
        &["merge-base", "--is-ancestor", branch_name, default_branch],
    )
    .is_ok();

    let not_locked = !run_git(repo_root, &["worktree", "list", "--porcelain"])
        .map(|list| {
            let mut in_target = false;
            for line in list.lines() {
                if let Some(p) = line.strip_prefix("worktree ") {
                    let listed =
                        std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
                    in_target = listed == canonical_wt;
                } else if in_target && line.starts_with("locked") {
                    return true;
                }
            }
            false
        })
        .unwrap_or(false);

    SafetyCheckReport {
        managed_by_kerb,
        clean_working_tree,
        merged_or_pushed,
        no_running_processes: !has_running_process,
        not_locked,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MergeRecycleOutcome {
    pub merged_commit: String,
    pub recycled: bool,
    pub freed_bytes: i64,
    pub report: SafetyCheckReport,
}

/// Auto-commits worktree changes (if dirty), merges the task branch into `default_branch`
/// with `--no-ff`, verifies all 5 safety conditions, and removes the worktree + branch when green.
pub fn merge_and_recycle(
    repo_root: &Path,
    worktree_path: &Path,
    branch_name: &str,
    default_branch: &str,
    commit_msg: &str,
    has_running_process: bool,
) -> Result<MergeRecycleOutcome, WorktreeError> {
    if has_running_process {
        return Err(WorktreeError::Git(
            "Worktree 内仍有运行中的子进程，请先中止后再合并".to_string(),
        ));
    }

    let freed_bytes = estimate_dir_bytes(worktree_path, 6);

    // 1. Commit uncommitted worktree changes onto the task branch
    let wt_status = run_git(worktree_path, &["status", "--porcelain"]).unwrap_or_default();
    if !wt_status.is_empty() {
        run_git(worktree_path, &["add", "-A"])?;
        run_git(
            worktree_path,
            &[
                "-c",
                "user.name=Kerb",
                "-c",
                "user.email=kerb@local",
                "commit",
                "-m",
                commit_msg,
            ],
        )?;
    }

    // 2. Ensure main repo is clean and on the target default branch
    let cur_branch = run_git(repo_root, &["symbolic-ref", "--short", "HEAD"])
        .unwrap_or_default();
    if cur_branch != default_branch {
        return Err(WorktreeError::Git(format!(
            "主仓库当前位于 `{cur_branch}` 而非目标分支 `{default_branch}`，请先切回目标分支"
        )));
    }
    let repo_status = run_git(repo_root, &["status", "--porcelain"]).unwrap_or_default();
    if !repo_status.is_empty() {
        return Err(WorktreeError::Git(
            "主仓库存在未提交改动，无法自动合并".to_string(),
        ));
    }

    // 3. Merge task branch into default branch (abort cleanly on conflict)
    let merge_res = run_git(
        repo_root,
        &[
            "-c",
            "user.name=Kerb",
            "-c",
            "user.email=kerb@local",
            "merge",
            "--no-ff",
            branch_name,
            "-m",
            commit_msg,
        ],
    );
    if let Err(err) = merge_res {
        let conflict_files: Vec<String> =
            run_git(repo_root, &["diff", "--name-only", "--diff-filter=U"])
                .unwrap_or_default()
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect();
        let _ = run_git(repo_root, &["merge", "--abort"]);
        if !conflict_files.is_empty() {
            return Err(WorktreeError::MergeConflict {
                files: conflict_files,
                detail: err.to_string(),
            });
        }
        return Err(WorktreeError::Git(format!("合并失败，已自动回滚 merge: {err}")));
    }

    let merged_commit =
        run_git(repo_root, &["rev-parse", "--short", "HEAD"]).unwrap_or_else(|_| "HEAD".to_string());

    // 4. Verify 5-condition safety gate before removing worktree & branch
    let report = check_merge_safety(repo_root, worktree_path, branch_name, default_branch, false);
    let mut recycled = false;
    if report.all_passed() {
        remove_worktree(repo_root, worktree_path, false)?;
        let _ = run_git(repo_root, &["branch", "-d", branch_name]);
        recycled = true;
    }

    Ok(MergeRecycleOutcome {
        merged_commit,
        recycled,
        freed_bytes: if recycled { freed_bytes } else { 0 },
        report,
    })
}

pub fn remove_worktree(
    repo_root: &Path,
    worktree_path: &Path,
    force: bool,
) -> Result<(), WorktreeError> {
    let wt_str = worktree_path.to_string_lossy().to_string();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&wt_str);
    run_git(repo_root, &args)?;
    Ok(())
}

/// Checks if a path is an existing local Git checkout (either linked worktree or direct main repo).
pub fn is_real_worktree(raw_path: &str) -> bool {
    let expanded = expand_tilde(raw_path);
    expanded.is_dir() && expanded.join(".git").exists()
}

/// Checks if a path is specifically a linked Git worktree (where `.git` is a `gitdir:` file,
/// NOT the main repository's `.git/` directory). Prevents accidental deletion of the main repo.
pub fn is_linked_worktree(raw_path: &str) -> bool {
    let expanded = expand_tilde(raw_path);
    expanded.is_dir() && expanded.join(".git").is_file()
}

/// Shared-checkout guard (borrowed from t3code `sharedCheckoutGuard.ts`):
/// returns titles of active tasks currently occupying the main repository directory directly.
pub fn find_busy_direct_checkout_tasks<'a>(
    repo_root: &Path,
    active_tasks: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<String> {
    let canon_repo = std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
    let mut busy = Vec::new();
    for (title, wt_path) in active_tasks {
        let expanded = expand_tilde(wt_path);
        let canon_wt = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        if canon_wt == canon_repo {
            busy.push(title.to_string());
        }
    }
    busy
}

/// One-click escape hatch (borrowed from t3code `editor.ts`): opens a task directory in an
/// external editor, terminal, or file manager.
pub fn open_in_external_target(dir: &Path, target: &str) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("目标目录不存在: {}", dir.display()));
    }
    let dir_str = dir.to_string_lossy().to_string();
    match target {
        "finder" => {
            #[cfg(target_os = "macos")]
            let status = Command::new("open").arg(&dir_str).status();
            #[cfg(not(target_os = "macos"))]
            let status = Command::new("xdg-open").arg(&dir_str).status();
            status
                .map_err(|e| format!("打开目录失败: {e}"))
                .and_then(|s| if s.success() { Ok(()) } else { Err("打开文件管理器失败".into()) })
        }
        "terminal" => {
            #[cfg(target_os = "macos")]
            let status = Command::new("open").args(["-a", "Terminal", &dir_str]).status();
            #[cfg(not(target_os = "macos"))]
            let status = Command::new("x-terminal-emulator").current_dir(dir).status();
            status
                .map_err(|e| format!("打开终端失败: {e}"))
                .and_then(|s| if s.success() { Ok(()) } else { Err("打开终端应用失败".into()) })
        }
        "cursor" | "vscode" | "zed" => {
            let (cli, mac_app) = match target {
                "cursor" => ("cursor", "Cursor"),
                "vscode" => ("code", "Visual Studio Code"),
                _ => ("zed", "Zed"),
            };
            if let Ok(status) = Command::new(cli).arg(&dir_str).status() {
                if status.success() {
                    return Ok(());
                }
            }
            #[cfg(target_os = "macos")]
            {
                let status = Command::new("open")
                    .args(["-a", mac_app, &dir_str])
                    .status()
                    .map_err(|e| format!("无法打开 {mac_app}: {e}"))?;
                if status.success() {
                    return Ok(());
                }
                return Err(format!("未找到 {mac_app}（可先安装或将其 CLI 加入 PATH）"));
            }
            #[cfg(not(target_os = "macos"))]
            {
                Err(format!("未找到命令 `{cli}`，请确认已安装并加入 PATH"))
            }
        }
        other => Err(format!("不支持的外部打开目标: {other}")),
    }
}

/// Scans `<worktree_root>/<repo>/<slug>` for directories no longer referenced by any active task.
pub fn scan_orphan_worktrees(
    worktree_root: &Path,
    active_paths: &[String],
) -> Vec<OrphanWorktreeInfo> {
    if !worktree_root.is_dir() {
        return Vec::new();
    }
    let active_set: std::collections::HashSet<PathBuf> = active_paths
        .iter()
        .map(|p| {
            let exp = expand_tilde(p);
            std::fs::canonicalize(&exp).unwrap_or(exp)
        })
        .collect();

    let mut orphans = Vec::new();
    let Ok(repos) = std::fs::read_dir(worktree_root) else {
        return orphans;
    };
    for repo_entry in repos.flatten() {
        let repo_path = repo_entry.path();
        if !repo_path.is_dir() {
            continue;
        }
        let Ok(wts) = std::fs::read_dir(&repo_path) else {
            continue;
        };
        for wt_entry in wts.flatten() {
            let wt_path = wt_entry.path();
            if !wt_path.is_dir() {
                continue;
            }
            let canon = std::fs::canonicalize(&wt_path).unwrap_or_else(|_| wt_path.clone());
            if !active_set.contains(&canon) {
                orphans.push(OrphanWorktreeInfo {
                    path: wt_path.to_string_lossy().to_string(),
                    size_bytes: estimate_dir_bytes(&wt_path, 5),
                });
            }
        }
    }
    orphans.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));
    orphans
}

/// Safely removes orphaned worktree directories strictly confined inside `worktree_root`.
pub fn clean_orphan_worktrees(worktree_root: &Path, active_paths: &[String]) -> (usize, i64) {
    let Ok(canon_root) = std::fs::canonicalize(worktree_root) else {
        return (0, 0);
    };
    let orphans = scan_orphan_worktrees(worktree_root, active_paths);
    let mut removed = 0usize;
    let mut freed_bytes = 0i64;
    for item in orphans {
        let p = PathBuf::from(&item.path);
        let Ok(canon_p) = std::fs::canonicalize(&p) else {
            continue;
        };
        if !canon_p.starts_with(&canon_root) || canon_p == canon_root {
            continue;
        }
        if std::fs::remove_dir_all(&canon_p).is_ok() {
            removed += 1;
            freed_bytes += item.size_bytes;
        }
    }
    (removed, freed_bytes)
}

/// Prunes stale `.git/worktrees/*` administrative entries after orphan directory cleanup.
pub fn prune_repo_worktrees(repo_root: &Path) {
    if repo_root.is_dir() && repo_root.join(".git").exists() {
        let _ = run_git(repo_root, &["worktree", "prune"]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_id;

    fn init_temp_git_repo(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kerb-wt-{}-{}", prefix, new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-b", "main"]);
        run(&["config", "user.email", "kerb@example.com"]);
        run(&["config", "user.name", "Kerb Test"]);
        std::fs::write(dir.join("hello.txt"), "line1\nline2\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-m", "init"]);
        dir
    }

    #[test]
    fn worktree_lifecycle_and_real_diff() {
        let repo = init_temp_git_repo("repo");
        let wt_root = std::env::temp_dir().join(format!("kerb-wt-root-{}", new_id()));

        let info = validate_git_repo(repo.to_str().unwrap()).expect("valid repo");
        assert_eq!(info.default_branch, "main");

        let wt = create_worktree(&info.root, &info.name, "main", "kerb/test-branch", &wt_root)
            .expect("create worktree");
        assert!(wt.path.exists());
        assert!(is_real_worktree(wt.path.to_str().unwrap()));

        // Modify tracked file + add untracked file
        std::fs::write(wt.path.join("hello.txt"), "line1\nline2-updated\nline3\n").unwrap();
        std::fs::write(wt.path.join("new_file.rs"), "pub fn ok() -> bool { true }\n").unwrap();

        let diff = collect_worktree_diff(&wt.path).expect("collect diff");
        assert_eq!(diff.changed_files.len(), 2);
        let hello = diff
            .diff_files
            .iter()
            .find(|f| f.path == "hello.txt")
            .expect("hello.txt diff present");
        assert_eq!(hello.added, 2);
        assert_eq!(hello.deleted, 1);

        let added = diff
            .diff_files
            .iter()
            .find(|f| f.path == "new_file.rs")
            .expect("new_file.rs diff present");
        assert_eq!(added.added, 1);
        assert_eq!(added.deleted, 0);
        assert!(diff.disk_usage_bytes > 0);

        let report = check_merge_safety(&info.root, &wt.path, "kerb/test-branch", "main", false);
        assert!(!report.clean_working_tree);

        remove_worktree(&info.root, &wt.path, true).expect("force remove worktree");
        assert!(!wt.path.exists());

        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }

    #[test]
    fn real_merge_and_five_condition_auto_recycle() {
        let repo = init_temp_git_repo("merge");
        // Put worktree under a path containing `/kerb/` so managed_by_kerb recognizes it
        let wt_root = std::env::temp_dir().join(format!("kerb-wt-merge-{}", new_id())).join("kerb");

        let wt = create_worktree(&repo, "repo", "main", "kerb/feature-ok", &wt_root).unwrap();
        std::fs::write(wt.path.join("feature.txt"), "shipped!\n").unwrap();

        let outcome = merge_and_recycle(
            &repo,
            &wt.path,
            "kerb/feature-ok",
            "main",
            "merge feature-ok",
            false,
        )
        .expect("merge and recycle should succeed");

        assert!(outcome.report.all_passed(), "report: {:?}", outcome.report);
        assert!(outcome.recycled);
        assert!(!wt.path.exists(), "worktree dir must be removed after merge");
        assert_eq!(
            std::fs::read_to_string(repo.join("feature.txt")).unwrap(),
            "shipped!\n"
        );

        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(wt_root.parent().unwrap());
    }

    #[test]
    fn check_merge_safety_detects_locked_worktree_via_canonical_path() {
        let repo = init_temp_git_repo("lock");
        let wt_root = std::env::temp_dir().join(format!("kerb-wt-lock-{}", new_id()));
        let wt = create_worktree(&repo, "repo", "main", "kerb/lock-check", &wt_root).unwrap();

        // Lock the worktree via git
        run_git(&repo, &["worktree", "lock", wt.path.to_str().unwrap()]).unwrap();

        // Create a symlink pointing to the same worktree directory
        let symlink_path = std::env::temp_dir().join(format!("kerb-wt-link-{}", new_id()));
        #[cfg(unix)]
        std::os::unix::fs::symlink(&wt.path, &symlink_path).unwrap();

        let report_real = check_merge_safety(&repo, &wt.path, "kerb/lock-check", "main", false);
        assert!(!report_real.not_locked, "real path must detect locked worktree");

        #[cfg(unix)]
        {
            let report_link =
                check_merge_safety(&repo, &symlink_path, "kerb/lock-check", "main", false);
            assert!(
                !report_link.not_locked,
                "symlink path must still detect locked worktree via canonicalize"
            );
        }

        // Unlock and verify not_locked flips back to true
        run_git(&repo, &["worktree", "unlock", wt.path.to_str().unwrap()]).unwrap();
        let report_unlocked = check_merge_safety(&repo, &wt.path, "kerb/lock-check", "main", false);
        assert!(report_unlocked.not_locked, "unlocked worktree should report not_locked=true");

        let _ = std::fs::remove_file(&symlink_path);
        let _ = remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }

    #[test]
    fn orphan_worktree_scan_and_clean() {
        let root = std::env::temp_dir().join(format!("kerb-orphan-{}", new_id()));
        let active = root.join("repo").join("active-wt");
        let orphan = root.join("repo").join("stale-wt");
        std::fs::create_dir_all(&active).unwrap();
        std::fs::create_dir_all(&orphan).unwrap();
        std::fs::write(orphan.join("junk.bin"), vec![1u8; 4096]).unwrap();

        let found = scan_orphan_worktrees(&root, &[active.to_string_lossy().to_string()]);
        assert_eq!(found.len(), 1);
        assert!(found[0].size_bytes >= 4096);

        let (removed, freed) =
            clean_orphan_worktrees(&root, &[active.to_string_lossy().to_string()]);
        assert_eq!(removed, 1);
        assert!(freed >= 4096);
        assert!(active.exists());
        assert!(!orphan.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_conflict_aborts_cleanly_and_returns_conflict_files() {
        let repo = init_temp_git_repo("conflict");
        let wt_root = std::env::temp_dir().join(format!("kerb-wt-conf-{}", new_id()));
        let wt = create_worktree(&repo, "repo", "main", "kerb/conflict-br", &wt_root).unwrap();

        // Mutate hello.txt differently on main and on task branch
        std::fs::write(repo.join("hello.txt"), "main change\n").unwrap();
        run_git(&repo, &["add", "hello.txt"]).unwrap();
        run_git(
            &repo,
            &["-c", "user.name=K", "-c", "user.email=k@l", "commit", "-m", "main edit"],
        )
        .unwrap();

        std::fs::write(wt.path.join("hello.txt"), "branch change\n").unwrap();

        let err = merge_and_recycle(
            &repo,
            &wt.path,
            "kerb/conflict-br",
            "main",
            "merge conflict test",
            false,
        )
        .expect_err("expected MergeConflict error");

        match err {
            WorktreeError::MergeConflict { files, .. } => {
                assert!(files.contains(&"hello.txt".to_string()));
            }
            other => panic!("expected MergeConflict, got {other:?}"),
        }

        // Main branch must be clean after abort
        assert!(run_git(&repo, &["status", "--porcelain"]).unwrap().is_empty());

        let _ = remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }

    #[test]
    fn temp_index_live_diff_and_omitted_lines_truncation() {
        let repo = init_temp_git_repo("livediff");
        let wt_root = std::env::temp_dir().join(format!("kerb-wt-live-{}", new_id()));
        let wt = create_worktree(&repo, "repo", "main", "kerb/live-diff", &wt_root).unwrap();

        // Modify tracked file + add brand-new untracked large file (>2000 lines)
        std::fs::write(wt.path.join("hello.txt"), "hello updated\n").unwrap();
        let big: String = (0..2105).map(|i| format!("line-{i}\n")).collect();
        std::fs::write(wt.path.join("big.txt"), big).unwrap();

        let summary = collect_worktree_diff(&wt.path).unwrap();
        let hello = summary.diff_files.iter().find(|f| f.path == "hello.txt").unwrap();
        assert!(hello.added >= 1);

        let big_snap = summary.diff_files.iter().find(|f| f.path == "big.txt").unwrap();
        assert!(big_snap.truncated, "expected >2000-line file to be truncated");
        assert!(big_snap.omitted_lines >= 100, "expected omitted_lines >= 100, got {}", big_snap.omitted_lines);
        assert_eq!(big_snap.lines.len(), MAX_DIFF_LINES_PER_FILE);

        // Real `.git/index` must stay untouched (no staged changes)
        let staged = run_git(&wt.path, &["diff", "--cached", "--name-only"]).unwrap();
        assert!(staged.is_empty(), "temp-index live diff must never stage into .git/index");

        let _ = remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }

    #[test]
    fn setup_hook_runs_env_and_rolls_back_on_failure() {
        let repo = init_temp_git_repo("setup-hook");
        let wt_root = std::env::temp_dir().join(format!("kerb-wt-setup-{}", new_id()));
        std::fs::write(repo.join(".env.local"), "SECRET=1\n").unwrap();

        // 1. Success path: copies .env.local from $KERB_ROOT_PATH into new worktree
        let wt = create_worktree_with_setup(
            &repo,
            "repo",
            "main",
            "kerb/setup-ok",
            &wt_root,
            Some("cp \"$KERB_ROOT_PATH/.env.local\" \"$KERB_WORKTREE_PATH/.env.local\""),
        )
        .expect("setup hook should succeed");
        assert!(is_linked_worktree(wt.path.to_str().unwrap()));
        assert!(!is_linked_worktree(repo.to_str().unwrap()));
        assert!(is_real_worktree(repo.to_str().unwrap()));
        assert_eq!(
            std::fs::read_to_string(wt.path.join(".env.local")).unwrap(),
            "SECRET=1\n"
        );

        // 2. Failure path: non-zero exit must roll back and remove the half-created worktree
        let fail_err = create_worktree_with_setup(
            &repo,
            "repo",
            "main",
            "kerb/setup-fail",
            &wt_root,
            Some("echo boom >&2 && exit 1"),
        )
        .expect_err("failing setup hook must error");
        assert!(fail_err.to_string().contains("已自动回滚清理"));
        assert!(!wt_root.join("repo").join("kerb-setup-fail").exists());

        // 3. Shared checkout guard detects direct main-repo occupation
        let busy = find_busy_direct_checkout_tasks(
            &repo,
            [
                ("Direct Task", repo.to_str().unwrap()),
                ("Isolated Task", wt.path.to_str().unwrap()),
            ],
        );
        assert_eq!(busy, vec!["Direct Task".to_string()]);

        let _ = remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }
}

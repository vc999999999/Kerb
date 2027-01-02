//! Git Worktree lifecycle, real unified diff collection, and 5-condition safe recycle check.

pub mod checkpoint;
mod squad;

pub use squad::{squad_clean_head, squad_integrate, squad_snapshot};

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

pub(crate) fn safe_relative_path(root: &Path, rel: &Path) -> bool {
    let mut current = root.to_path_buf();
    if rel.as_os_str().is_empty() || root.is_symlink() {
        return false;
    }
    for part in rel.components() {
        let std::path::Component::Normal(name) = part else {
            return false;
        };
        current.push(name);
        if current.is_symlink() || name.eq_ignore_ascii_case(".git") {
            return false;
        }
    }
    true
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

pub(crate) fn git_command(repo_dir: &Path) -> Command {
    let mut cmd = Command::new(if cfg!(target_os = "macos") {
        "/usr/bin/git"
    } else {
        "git"
    });
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd.env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .arg("-C")
        .arg(repo_dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "merge.autoStash=false",
            // Without this, non-ASCII paths come back octal-escaped and quoted, so the
            // parsed diff path is no longer a real path the UI or review comments can use.
            "-c",
            "core.quotePath=false",
        ]);
    cmd
}

fn validate_branch(repo: &Path, branch: &str) -> Result<(), WorktreeError> {
    if branch.starts_with('-') || branch.starts_with("@{") || branch.is_empty() {
        return Err(WorktreeError::Git("无效分支名".into()));
    }
    run_git(repo, &["check-ref-format", &format!("refs/heads/{branch}")])?;
    Ok(())
}

/// Pin the start point before creating a worktree or computing a cumulative diff.
fn resolve_commit(repo: &Path, base: &str) -> Result<String, WorktreeError> {
    if base != "HEAD" && !checkpoint::is_valid_oid(base) {
        validate_branch(repo, base)?;
        // A relay passes the engineer's short branch name. Git's normal revision
        // lookup prefers a same-named tag, which could silently drop their commits.
        if !base.starts_with("refs/") {
            let branch = format!("refs/heads/{base}");
            if let Ok(oid) = run_git(repo, &["show-ref", "--verify", "--hash", &branch]) {
                return Ok(oid);
            }
        }
    }
    run_git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{base}^{{commit}}"),
        ],
    )
}

pub(super) fn run_git_with_env(
    repo_dir: &Path,
    args: &[&str],
    index_file: Option<&Path>,
) -> Result<String, WorktreeError> {
    // Force LC_ALL=C (borrowed from herdr) so Git error messages are locale-independent.
    let mut cmd = git_command(repo_dir);
    if index_file.is_some() {
        cmd.args(no_filter_overrides(repo_dir));
    }
    cmd.args(args);
    if let Some(idx) = index_file {
        cmd.env("GIT_INDEX_FILE", idx);
    }
    let output = cmd.output()?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end()
            .to_string());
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

fn run_git(repo_dir: &Path, args: &[&str]) -> Result<String, WorktreeError> {
    run_git_with_env(repo_dir, args, None)
}

/// `-c` overrides that turn every configured filter driver except git-lfs into a no-op.
/// A filter runs an arbitrary program, and the shadow-index paths call `git add -A` and
/// `git checkout-index` outside any agent approval chain, so a repo-configured driver would
/// execute there. `process` counts: git prefers it over `clean` and `smudge`, and a
/// `smudge`-only driver runs on restore. `required=false` keeps git from dying on a
/// neutralised driver, so the snapshot holds the raw worktree bytes instead.
fn no_filter_overrides(repo_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let Ok(listing) = run_git(
        repo_dir,
        &[
            "config",
            "--get-regexp",
            r"^filter\..*\.(clean|smudge|process)$",
        ],
    ) else {
        return out;
    };
    let mut neutralised: Vec<&str> = Vec::new();
    for line in listing.lines() {
        let Some((key, command)) = line.split_once(' ') else {
            continue;
        };
        if command.contains("git-lfs") {
            continue;
        }
        out.push("-c".to_string());
        out.push(format!("{key}="));
        let driver = key
            .strip_prefix("filter.")
            .and_then(|rest| rest.rsplit_once('.'))
            .map(|(driver, _)| driver);
        if let Some(driver) = driver {
            if !neutralised.contains(&driver) {
                neutralised.push(driver);
            }
        }
    }
    for driver in neutralised {
        out.push("-c".to_string());
        out.push(format!("filter.{driver}.required=false"));
    }
    out
}

pub fn validate_git_repo(raw_path: &str) -> Result<RepoInfo, WorktreeError> {
    let expanded = expand_tilde(raw_path);
    if !expanded.is_absolute() || !expanded.is_dir() || raw_path.contains(['\n', '\r']) {
        return Err(WorktreeError::InvalidRepo(format!(
            "路径不存在: {}",
            expanded.display()
        )));
    }
    let root_str = run_git(&expanded, &["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(root_str).canonicalize()?;
    if !root.join(".git").is_dir() || root.join(".git").is_symlink() {
        return Err(WorktreeError::InvalidRepo("请选择 Git 主工作目录".into()));
    }
    let name = root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo")
        .to_string();
    let default_branch = run_git(&root, &["symbolic-ref", "--short", "HEAD"])?;
    validate_branch(&root, &default_branch)?;
    run_git(&root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    Ok(RepoInfo {
        root,
        name,
        default_branch,
    })
}

// The marker lives in Git's administrative directory, never in checked-out content.
#[derive(Debug, Serialize, Deserialize)]
struct Ownership {
    repo: PathBuf,
    path: PathBuf,
    branch: String,
}

fn admin_dir(wt: &Path) -> Option<PathBuf> {
    let git = wt.join(".git");
    if git.is_symlink() || !git.is_file() {
        return None;
    }
    let pointer = std::fs::read_to_string(&git).ok()?;
    let admin = Path::new(pointer.trim_end().strip_prefix("gitdir: ")?)
        .canonicalize()
        .ok()?;
    let backlink = std::fs::read_to_string(admin.join("gitdir")).ok()?;
    (Path::new(backlink.trim_end()).canonicalize().ok()? == git.canonicalize().ok()?)
        .then_some(admin)
}

fn ownership(wt: &Path) -> Option<Ownership> {
    if wt.is_symlink() {
        return None;
    }
    let admin = admin_dir(wt)?;
    let marker = admin.join("kerb-owner.json");
    if marker.is_symlink() {
        return None;
    }
    let owner: Ownership = serde_json::from_slice(&std::fs::read(marker).ok()?).ok()?;
    if owner.path != wt.canonicalize().ok()?
        || admin.parent()? != owner.repo.join(".git/worktrees")
        || !owner.branch.starts_with("kerb/")
    {
        return None;
    }
    Some(owner)
}

fn managed(repo: &Path, wt: &Path, branch: &str) -> bool {
    ownership(wt).is_some_and(|owner| {
        repo.canonicalize().ok().as_ref() == Some(&owner.repo) && owner.branch == branch
    })
}

pub fn is_git_workspace(path: &Path) -> bool {
    let git_entry = path.join(".git");
    git_entry.is_dir() && !git_entry.is_symlink()
}

/// Validates either a local Git repository (returning its default branch) or an ordinary
/// local directory (returning `default_branch = "local"`).
pub fn validate_workspace(raw_path: &str) -> Result<RepoInfo, WorktreeError> {
    match validate_git_repo(raw_path) {
        Ok(info) => Ok(info),
        Err(git_err) => {
            let expanded = expand_tilde(raw_path);
            if !expanded.is_absolute() || !expanded.is_dir() || raw_path.contains(['\n', '\r']) {
                return Err(WorktreeError::InvalidRepo(format!(
                    "路径不存在或不是文件夹: {}",
                    expanded.display()
                )));
            }
            let root = expanded.canonicalize()?;
            if root.parent().is_none() {
                return Err(WorktreeError::InvalidRepo(
                    "不能将系统根目录作为工作区".into(),
                ));
            }
            if root.join(".git").exists() {
                return Err(git_err);
            }
            let name = root
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace")
                .to_string();
            Ok(RepoInfo {
                root,
                name,
                default_branch: "local".to_string(),
            })
        }
    }
}

pub fn task_workspace(
    project: &crate::protocol::Project,
    task: &crate::protocol::Task,
) -> Result<PathBuf, String> {
    let repo = expand_tilde(&project.repo_path);
    let wt = expand_tilde(&task.worktree_path);
    if task.project_id != project.id
        || task.state.is_hidden_archive()
        || !wt.is_absolute()
        || wt.canonicalize().ok().as_ref() != Some(&wt)
        || repo.canonicalize().ok().as_ref() != Some(&repo)
    {
        return Err("工作区已丢失或与项目不匹配".into());
    }
    if is_git_workspace(&repo) {
        if wt != repo && !managed(&repo, &wt, &task.branch_name) {
            return Err("工作区已丢失或与项目不匹配".into());
        }
        if run_git(&wt, &["symbolic-ref", "--short", "HEAD"])
            .as_deref()
            .ok()
            != Some(&task.branch_name)
        {
            return Err("工作区分支与任务不匹配".into());
        }
        return Ok(wt);
    }
    if project.default_branch != "local" || wt != repo || repo.join(".git").exists() {
        return Err("本地工作目录已变更或包含无效 Git 标记".into());
    }
    Ok(wt)
}

pub fn create_worktree(
    repo_root: &Path,
    repo_name: &str,
    base_branch: &str,
    branch_name: &str,
    worktree_root: &Path,
) -> Result<WorktreeInfo, WorktreeError> {
    let base_commit = resolve_commit(repo_root, base_branch)?;
    validate_branch(repo_root, branch_name)?;
    if !branch_name.starts_with("kerb/")
        || !worktree_root.is_absolute()
        || !matches!(
            Path::new(repo_name)
                .components()
                .collect::<Vec<_>>()
                .as_slice(),
            [std::path::Component::Normal(_)]
        )
        || repo_name.contains(['/', '\\', '\n', '\r'])
    {
        return Err(WorktreeError::InvalidRepo(
            "无效的 Worktree 路径或分支".into(),
        ));
    }
    std::fs::create_dir_all(worktree_root)?;
    let root = worktree_root.canonicalize()?;
    let parent = root.join(repo_name);
    if parent.is_symlink() {
        return Err(WorktreeError::InvalidRepo(
            "Worktree 父路径不允许符号链接".into(),
        ));
    }
    std::fs::create_dir_all(&parent)?;
    let wt_path = parent.join(branch_to_slug(branch_name));
    if parent.canonicalize()? != parent || wt_path.try_exists()? || wt_path.is_symlink() {
        return Err(WorktreeError::InvalidRepo(
            "Worktree 路径已占用或越界".into(),
        ));
    }
    let wt_str = wt_path.to_string_lossy().to_string();
    run_git(
        repo_root,
        &["worktree", "add", "-b", branch_name, &wt_str, &base_commit],
    )?;

    // From here on the branch and directory exist. Any failure must undo them, or the next
    // attempt for the same branch dies on "branch already exists" with no record in the store.
    let registered = (|| -> Result<WorktreeInfo, WorktreeError> {
        let admin = admin_dir(&wt_path)
            .ok_or_else(|| WorktreeError::Git("无法验证 Git Worktree".into()))?;
        let owner = Ownership {
            repo: repo_root.canonicalize()?,
            path: wt_path.canonicalize()?,
            branch: branch_name.into(),
        };
        if admin.parent() != Some(owner.repo.join(".git/worktrees").as_path()) {
            return Err(WorktreeError::Git("Git Worktree 归属不符".into()));
        }
        std::fs::write(
            admin.join("kerb-owner.json"),
            serde_json::to_vec(&owner).map_err(std::io::Error::other)?,
        )?;
        Ok(WorktreeInfo {
            path: wt_path.clone(),
            branch: branch_name.to_string(),
            base_commit,
            managed_by_kerb: true,
        })
    })();

    match registered {
        Ok(info) => Ok(info),
        Err(err) => {
            // The ownership marker may not have been written yet, so bypass the ownership check.
            let _ = run_git(repo_root, &["worktree", "remove", "--force", &wt_str]);
            let _ = run_git(repo_root, &["branch", "-D", branch_name]);
            Err(WorktreeError::Git(format!(
                "注册 Git Worktree 失败（已自动回滚清理）: {err}"
            )))
        }
    }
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
    // Setup is an explicit, trusted local executable. Do not interpret persisted text as shell code.
    let Some(raw) = setup_command.map(str::trim).filter(|s| !s.is_empty()) else {
        return create_worktree(
            repo_root,
            repo_name,
            base_branch,
            branch_name,
            worktree_root,
        );
    };
    let hook = expand_tilde(raw);
    if !hook.is_absolute() || !hook.is_file() {
        return Err(WorktreeError::InvalidRepo(
            "初始化脚本须为仓库与 Worktree 之外的可信可执行文件绝对路径".into(),
        ));
    }
    let canon_hook = hook.canonicalize()?;
    let canon_repo = repo_root.canonicalize()?;
    let canon_wt_root = worktree_root.canonicalize().ok();
    if hook.starts_with(repo_root)
        || hook.starts_with(worktree_root)
        || canon_hook.starts_with(&canon_repo)
        || canon_wt_root
            .as_ref()
            .is_some_and(|root| canon_hook.starts_with(root))
    {
        return Err(WorktreeError::InvalidRepo(
            "初始化脚本须为仓库与 Worktree 之外的可信可执行文件绝对路径".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if canon_hook.metadata()?.permissions().mode() & 0o111 == 0 {
            return Err(WorktreeError::InvalidRepo(
                "初始化脚本必须具有可执行权限".into(),
            ));
        }
    }
    let wt = create_worktree(
        repo_root,
        repo_name,
        base_branch,
        branch_name,
        worktree_root,
    )?;
    let mut cmd = Command::new(canon_hook);
    cmd.current_dir(&wt.path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("CDPATH")
        .env("KERB_ROOT_PATH", repo_root)
        .env("KERB_WORKTREE_PATH", &wt.path)
        .env(
            "KERB_WORKSPACE_NAME",
            wt.path.file_name().unwrap_or_default(),
        )
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let result = cmd.spawn().and_then(|mut child| {
        let start = std::time::Instant::now();
        let result = loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break Ok(()),
                Ok(Some(status)) => break Err(std::io::Error::other(status.to_string())),
                Err(e) => break Err(e),
                Ok(None) if start.elapsed().as_secs() >= 120 => {
                    break Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "初始化超过 120 秒",
                    ))
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        };
        #[cfg(unix)]
        if let Some(pid) = i32::try_from(child.id()).ok().filter(|&p| p > 1) {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
        if result.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        result
    });
    if let Err(err) = result {
        remove_worktree(repo_root, &wt.path, true)?;
        run_git(repo_root, &["branch", "-D", branch_name])?;
        return Err(WorktreeError::Git(format!(
            "Worktree 初始化脚本失败（已自动回滚清理）: {err}"
        )));
    }
    Ok(wt)
}

pub fn collect_worktree_diff(worktree_path: &Path) -> Result<WorktreeDiffSummary, WorktreeError> {
    // Fast path (Section 7.1): isolated temporary GIT_INDEX_FILE captures both tracked
    // changes and untracked files in one pass without ever touching the real `.git/index`.
    let unified = checkpoint::diff_working_tree_via_temp_index(worktree_path)?;
    Ok(summarize_diff(worktree_path, &unified))
}

fn summarize_diff(worktree_path: &Path, unified: &str) -> WorktreeDiffSummary {
    let diff_files = parse_unified_diff(unified);
    let changed_files = diff_files
        .iter()
        .map(|snap| ChangedFileStat {
            path: snap.path.clone(),
            added: snap.added,
            deleted: snap.deleted,
        })
        .collect();
    WorktreeDiffSummary {
        changed_files,
        diff_files,
        disk_usage_bytes: estimate_dir_bytes(worktree_path, DISK_SCAN_MAX_DEPTH),
    }
}

/// A single diff line longer than this is stored clipped: one minified line must not
/// travel through the event store and the UI in full.
const MAX_DIFF_LINE_BYTES: usize = 8 * 1024;
/// Total text budget for one file's diff lines.
const MAX_DIFF_FILE_BYTES: usize = 4 * 1024 * 1024;

fn clip_at_char_boundary(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Appends one diff line under both the line and byte budgets, marking the snapshot
/// truncated instead of silently dropping or over-buffering the text.
fn push_diff_line(
    snap: &mut DiffFileSnapshot,
    num: i64,
    kind: &str,
    line: &str,
    budget: &mut usize,
) {
    if snap.lines.len() >= MAX_DIFF_LINES_PER_FILE || *budget >= MAX_DIFF_FILE_BYTES {
        snap.truncated = true;
        snap.omitted_lines += 1;
        return;
    }
    let mut text = clip_at_char_boundary(line, MAX_DIFF_LINE_BYTES);
    if text.len() < line.len() {
        snap.truncated = true;
    }
    if *budget + text.len() > MAX_DIFF_FILE_BYTES {
        let room = MAX_DIFF_FILE_BYTES.saturating_sub(*budget);
        text = clip_at_char_boundary(&text, room);
        snap.truncated = true;
    }
    *budget += text.len();
    snap.lines.push(DiffLineItem {
        num,
        kind: kind.to_string(),
        text,
    });
}

pub(crate) fn parse_unified_diff(raw: &str) -> Vec<DiffFileSnapshot> {
    let mut files: Vec<DiffFileSnapshot> = Vec::new();
    let mut current: Option<DiffFileSnapshot> = None;
    let mut new_line_num: i64 = 0;
    let mut budget: usize = 0;

    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(finished) = current.take() {
                files.push(finished);
            }
            let path = rest.split(" b/").nth(1).unwrap_or(rest).trim().to_string();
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
            budget = 0;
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
            push_diff_line(snap, new_line_num, "hunk", line, &mut budget);
            continue;
        }

        if line.starts_with('+') {
            snap.added += 1;
            push_diff_line(snap, new_line_num, "add", line, &mut budget);
            new_line_num += 1;
        } else if line.starts_with('-') {
            snap.deleted += 1;
            push_diff_line(snap, new_line_num, "del", line, &mut budget);
        } else if line.starts_with(' ') {
            push_diff_line(snap, new_line_num, "ctx", line, &mut budget);
            new_line_num += 1;
        }
    }

    if let Some(finished) = current {
        files.push(finished);
    }
    files
}

/// Deep enough for real repositories. A shallow fixed limit silently reported zero bytes
/// for everything below it, so the disk quota could not see the files it was meant to bound.
pub const DISK_SCAN_MAX_DEPTH: usize = 32;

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
    let canonical_wt = worktree_path.canonicalize().unwrap_or_default();
    let managed_by_kerb = managed(repo_root, worktree_path, branch_name)
        && run_git(worktree_path, &["symbolic-ref", "--short", "HEAD"])
            .as_deref()
            .ok()
            == Some(branch_name);

    let clean_working_tree = run_git(worktree_path, &["status", "--porcelain"])
        .map(|out| out.is_empty())
        .unwrap_or(false);

    let merged_or_pushed = run_git(
        repo_root,
        &["merge-base", "--is-ancestor", branch_name, default_branch],
    )
    .is_ok();

    let not_locked = run_git(repo_root, &["worktree", "list", "--porcelain"]).is_ok_and(|list| {
        list.split("\n\n").any(|record| {
            let mut lines = record.lines();
            let matches = lines
                .next()
                .and_then(|line| line.strip_prefix("worktree "))
                .and_then(|p| Path::new(p).canonicalize().ok())
                .as_ref()
                == Some(&canonical_wt);
            matches && !lines.any(|line| line.starts_with("locked"))
        })
    });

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
    merge_reviewed_and_recycle(
        repo_root,
        worktree_path,
        branch_name,
        default_branch,
        commit_msg,
        has_running_process,
        None,
    )
}

/// A reviewed squad patch must not go through the solo auto-commit path.
/// Merge the actual reviewed object, even if a branch moves after validation.
pub fn merge_reviewed_and_recycle(
    repo_root: &Path,
    worktree_path: &Path,
    branch_name: &str,
    default_branch: &str,
    commit_msg: &str,
    has_running_process: bool,
    reviewed_oid: Option<&str>,
) -> Result<MergeRecycleOutcome, WorktreeError> {
    if has_running_process {
        return Err(WorktreeError::Git(
            "Worktree 内仍有运行中的子进程，请先中止后再合并".to_string(),
        ));
    }

    let freed_bytes = estimate_dir_bytes(worktree_path, DISK_SCAN_MAX_DEPTH);

    validate_branch(repo_root, branch_name)?;
    validate_branch(repo_root, default_branch)?;
    let pre = check_merge_safety(repo_root, worktree_path, branch_name, default_branch, false);
    if !pre.managed_by_kerb || !pre.not_locked || branch_name == default_branch {
        return Err(WorktreeError::Git(
            "拒绝合并未受管、已锁定或分支不匹配的工作区".into(),
        ));
    }
    if run_git(repo_root, &["rev-parse", "--verify", "-q", "MERGE_HEAD"]).is_ok() {
        return Err(WorktreeError::Git("主仓库存在未完成的合并".into()));
    }
    // 1. Ensure main repo is clean and on the target default branch
    let cur_branch = run_git(repo_root, &["symbolic-ref", "--short", "HEAD"])?;
    if cur_branch != default_branch {
        return Err(WorktreeError::Git(format!(
            "主仓库当前位于 `{cur_branch}` 而非目标分支 `{default_branch}`，请先切回目标分支"
        )));
    }
    let repo_status = run_git(repo_root, &["status", "--porcelain"])?;
    if !repo_status.is_empty() {
        return Err(WorktreeError::Git(
            "主仓库存在未提交改动，无法自动合并".to_string(),
        ));
    }

    // 2. Commit uncommitted worktree changes onto the task branch
    let wt_status = run_git(worktree_path, &["status", "--porcelain"])?;
    if let Some(oid) = reviewed_oid {
        if squad_clean_head(worktree_path).map_err(WorktreeError::Git)? != oid {
            return Err(WorktreeError::Git("小队版本已变化，请重新审查".into()));
        }
    } else if !wt_status.is_empty() {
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
            reviewed_oid.unwrap_or(branch_name),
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
        if run_git(repo_root, &["rev-parse", "--verify", "-q", "MERGE_HEAD"]).is_err() {
            return Err(WorktreeError::Git(format!("合并失败，保留工作区: {err}")));
        }
        run_git(repo_root, &["merge", "--abort"]).map_err(|abort| {
            WorktreeError::Git(format!("合并失败: {err}，自动中止失败: {abort}"))
        })?;
        if !conflict_files.is_empty() {
            return Err(WorktreeError::MergeConflict {
                files: conflict_files,
                detail: err.to_string(),
            });
        }
        return Err(WorktreeError::Git(format!(
            "合并失败，已自动回滚 merge: {err}"
        )));
    }

    let merged_commit = run_git(repo_root, &["rev-parse", "--short", "HEAD"])
        .unwrap_or_else(|_| "HEAD".to_string());

    // 4. Verify 5-condition safety gate before removing worktree & branch
    let report = check_merge_safety(repo_root, worktree_path, branch_name, default_branch, false);
    let mut recycled = false;
    if report.all_passed() {
        // `git status --porcelain` hides ignored files, so the gate above calls the tree
        // clean while `git worktree remove` would still delete them. Never auto-recycle
        // over local files the repository never tracked.
        match list_ignored_files(worktree_path) {
            Ok(ignored) if !ignored.is_empty() => {}
            Ok(_) => {
                remove_worktree(repo_root, worktree_path, false)?;
                let _ = run_git(repo_root, &["branch", "-d", branch_name]);
                recycled = true;
            }
            // Unreadable status: keep the worktree rather than risk deleting it.
            Err(_) => {}
        }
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
    if !ownership(worktree_path)
        .is_some_and(|o| repo_root.canonicalize().ok().as_ref() == Some(&o.repo))
    {
        return Err(WorktreeError::Git("拒绝删除未受管的工作区".into()));
    }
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

/// Untracked, non-ignored files: exactly the files `git add -A` would start tracking.
pub fn list_untracked_files(worktree_path: &Path) -> Result<Vec<String>, WorktreeError> {
    let out = run_git(
        worktree_path,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    Ok(split_nul_paths(&out))
}

fn split_nul_paths(out: &str) -> Vec<String> {
    out.split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn extend_nul_paths(paths: &mut Vec<String>, out: &str) {
    for path in split_nul_paths(out) {
        if !paths.iter().any(|existing| existing == &path) {
            paths.push(path);
        }
    }
}

/// Files already present on `branch`. Used to tell a newly introduced secret path
/// apart from a file the default branch already tracks on purpose.
pub fn list_tracked_files_on_branch(
    repo_root: &Path,
    branch: &str,
) -> Result<Vec<String>, WorktreeError> {
    validate_branch(repo_root, branch)?;
    Ok(split_nul_paths(&run_git(
        repo_root,
        &["ls-tree", "-r", "--name-only", "-z", branch],
    )?))
}

/// Paths a merge would carry onto the default branch: commits unique to the task
/// branch, plus staged, unstaged and untracked files that `git add -A` would commit.
pub fn list_paths_pending_merge(
    worktree_path: &Path,
    default_branch: &str,
) -> Result<Vec<String>, WorktreeError> {
    validate_branch(worktree_path, default_branch)?;
    let mut paths = Vec::new();
    let committed = run_git(
        worktree_path,
        &[
            "diff",
            "--name-only",
            "-z",
            &format!("{default_branch}...HEAD"),
        ],
    )?;
    extend_nul_paths(&mut paths, &committed);
    let unstaged = run_git(worktree_path, &["diff", "--name-only", "-z", "HEAD"])?;
    extend_nul_paths(&mut paths, &unstaged);
    let staged = run_git(worktree_path, &["diff", "--name-only", "-z", "--cached"])?;
    extend_nul_paths(&mut paths, &staged);
    extend_nul_paths(
        &mut paths,
        &run_git(
            worktree_path,
            &["ls-files", "--others", "--exclude-standard", "-z"],
        )?,
    );
    Ok(paths)
}

/// Files Git ignores. They are invisible to `git status --porcelain`, so a tree holding
/// only ignored files still looks clean while `git worktree remove` deletes them.
pub fn list_ignored_files(worktree_path: &Path) -> Result<Vec<String>, WorktreeError> {
    let out = run_git(worktree_path, &["status", "--porcelain", "--ignored"])?;
    Ok(out
        .lines()
        .filter_map(|line| line.strip_prefix("!! "))
        .map(str::to_owned)
        .collect())
}

/// True when the tree has staged, unstaged or untracked changes, i.e. what
/// `git worktree remove` refuses to discard unless it is forced.
pub fn has_uncommitted_changes(worktree_path: &Path) -> Result<bool, WorktreeError> {
    Ok(!run_git(worktree_path, &["status", "--porcelain"])?.is_empty())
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
            let status = Command::new("/usr/bin/open").arg(&dir_str).status();
            #[cfg(not(target_os = "macos"))]
            let status = Command::new("xdg-open").arg(&dir_str).status();
            status
                .map_err(|e| format!("打开目录失败: {e}"))
                .and_then(|s| {
                    if s.success() {
                        Ok(())
                    } else {
                        Err("打开文件管理器失败".into())
                    }
                })
        }
        "terminal" => {
            #[cfg(target_os = "macos")]
            let status = Command::new("/usr/bin/open")
                .args(["-a", "Terminal", &dir_str])
                .status();
            #[cfg(not(target_os = "macos"))]
            let status = Command::new("x-terminal-emulator")
                .current_dir(dir)
                .status();
            status
                .map_err(|e| format!("打开终端失败: {e}"))
                .and_then(|s| {
                    if s.success() {
                        Ok(())
                    } else {
                        Err("打开终端应用失败".into())
                    }
                })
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
                let status = Command::new("/usr/bin/open")
                    .args(["-a", mac_app, &dir_str])
                    .status()
                    .map_err(|e| format!("无法打开 {mac_app}: {e}"))?;
                if status.success() {
                    return Ok(());
                }
                Err(format!("未找到 {mac_app}（可先安装或将其 CLI 加入 PATH）"))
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
        if !repo_path.is_dir() || repo_path.is_symlink() {
            continue;
        }
        let Ok(wts) = std::fs::read_dir(&repo_path) else {
            continue;
        };
        for wt_entry in wts.flatten() {
            let wt_path = wt_entry.path();
            if !wt_path.is_dir() || ownership(&wt_path).is_none() {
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
    orphans.sort_by_key(|item| std::cmp::Reverse(item.size_bytes));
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
        let Some(owner) = ownership(&p) else {
            continue;
        };
        if remove_worktree(&owner.repo, &p, false).is_ok() {
            removed += 1;
            freed_bytes += item.size_bytes;
        }
    }
    (removed, freed_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_id;

    #[test]
    fn estimate_dir_bytes_counts_files_below_the_old_six_level_limit() {
        let dir = std::env::temp_dir().join(format!("kerb-depth-{}", new_id()));
        let deep = dir.join("a/b/c/d/e/f/g/h/i/j");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("deep.bin"), vec![0u8; 4096]).unwrap();

        let bytes = estimate_dir_bytes(&dir, DISK_SCAN_MAX_DEPTH);
        assert!(
            bytes >= 4096,
            "a file below the old 6-level limit must still count toward the quota: {bytes}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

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
        std::fs::write(
            wt.path.join("new_file.rs"),
            "pub fn ok() -> bool { true }\n",
        )
        .unwrap();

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
        let wt_root = std::env::temp_dir()
            .join(format!("kerb-wt-merge-{}", new_id()))
            .join("kerb");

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
        assert!(
            !wt.path.exists(),
            "worktree dir must be removed after merge"
        );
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
        assert!(
            !report_real.not_locked,
            "real path must detect locked worktree"
        );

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
        assert!(
            report_unlocked.not_locked,
            "unlocked worktree should report not_locked=true"
        );

        let _ = std::fs::remove_file(&symlink_path);
        let _ = remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }

    #[test]
    fn orphan_worktree_scan_and_clean() {
        let root = std::env::temp_dir().join(format!("kerb-orphan-{}", new_id()));
        let active = root.join("repo").join("active-wt");
        let repo = init_temp_git_repo("orphan");
        std::fs::create_dir_all(&active).unwrap();
        let orphan = create_worktree(&repo, "repo", "main", "kerb/stale-wt", &root)
            .unwrap()
            .path;
        let foreign = root.join("repo").join("foreign");
        std::fs::create_dir_all(&foreign).unwrap();
        std::fs::write(foreign.join("junk.bin"), vec![1u8; 4096]).unwrap();
        let found = scan_orphan_worktrees(&root, &[active.to_string_lossy().to_string()]);
        assert_eq!(found.len(), 1);
        assert!(found[0].size_bytes > 0);

        let (removed, freed) =
            clean_orphan_worktrees(&root, &[active.to_string_lossy().to_string()]);
        assert_eq!(removed, 1);
        assert!(freed > 0);
        assert!(foreign.exists());
        let _ = std::fs::remove_dir_all(repo);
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
            &[
                "-c",
                "user.name=K",
                "-c",
                "user.email=k@l",
                "commit",
                "-m",
                "main edit",
            ],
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
        assert!(run_git(&repo, &["status", "--porcelain"])
            .unwrap()
            .is_empty());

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
        let hello = summary
            .diff_files
            .iter()
            .find(|f| f.path == "hello.txt")
            .unwrap();
        assert!(hello.added >= 1);

        let big_snap = summary
            .diff_files
            .iter()
            .find(|f| f.path == "big.txt")
            .unwrap();
        assert!(
            big_snap.truncated,
            "expected >2000-line file to be truncated"
        );
        assert!(
            big_snap.omitted_lines >= 100,
            "expected omitted_lines >= 100, got {}",
            big_snap.omitted_lines
        );
        assert_eq!(big_snap.lines.len(), MAX_DIFF_LINES_PER_FILE);

        // Real `.git/index` must stay untouched (no staged changes)
        let staged = run_git(&wt.path, &["diff", "--cached", "--name-only"]).unwrap();
        assert!(
            staged.is_empty(),
            "temp-index live diff must never stage into .git/index"
        );

        let _ = remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }

    #[test]
    fn setup_hook_runs_env_and_rolls_back_on_failure() {
        let repo = init_temp_git_repo("setup-hook");
        let wt_root = std::env::temp_dir().join(format!("kerb-wt-setup-{}", new_id()));
        std::fs::write(repo.join(".env.local"), "SECRET=1\n").unwrap();

        use std::os::unix::fs::PermissionsExt;
        let script = std::env::temp_dir().join(format!("kerb-hook-{}", new_id()));
        std::fs::write(
            &script,
            "#!/bin/sh\ncp \"$KERB_ROOT_PATH/.env.local\" \"$KERB_WORKTREE_PATH/.env.local\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(create_worktree_with_setup(
            &repo,
            "repo",
            "main",
            "kerb/reject",
            &wt_root,
            Some("echo injected > file")
        )
        .is_err());
        // 1. Success path: copies .env.local from $KERB_ROOT_PATH into new worktree
        let wt = create_worktree_with_setup(
            &repo,
            "repo",
            "main",
            "kerb/setup-ok",
            &wt_root,
            script.to_str(),
        )
        .expect("setup hook should succeed");
        assert!(is_linked_worktree(wt.path.to_str().unwrap()));
        assert!(!is_linked_worktree(repo.to_str().unwrap()));
        assert!(is_real_worktree(repo.to_str().unwrap()));
        assert_eq!(
            std::fs::read_to_string(wt.path.join(".env.local")).unwrap(),
            "SECRET=1\n"
        );

        std::fs::remove_file(script).unwrap();
        // 2. Failure path: non-zero exit must roll back and remove the half-created worktree
        let fail_err = create_worktree_with_setup(
            &repo,
            "repo",
            "main",
            "kerb/setup-fail",
            &wt_root,
            Some("/usr/bin/false"),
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

    #[test]
    fn merge_preflight_never_mutates_dirty_main_or_task_branch() {
        let repo = init_temp_git_repo("merge-fail");
        let root = std::env::temp_dir().join(format!("kerb-test-{}", new_id()));
        let wt = create_worktree(&repo, "repo", "main", "kerb/stay", &root).unwrap();
        let before = run_git(&repo, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(repo.join("hello.txt"), "local change").unwrap();
        std::fs::write(wt.path.join("hello.txt"), "pending change").unwrap();
        let merge = |name: &str| merge_and_recycle(&repo, &wt.path, name, "main", "merge", false);
        assert!(merge(&wt.branch)
            .unwrap_err()
            .to_string()
            .contains("未提交"));
        assert!(merge("--help").is_err());
        assert_eq!(run_git(&wt.path, &["rev-parse", "HEAD"]).unwrap(), before);
        assert_eq!(
            std::fs::read_to_string(repo.join("hello.txt")).unwrap(),
            "local change"
        );
        assert_eq!(
            std::fs::read_to_string(wt.path.join("hello.txt")).unwrap(),
            "pending change"
        );
        assert_eq!(clean_orphan_worktrees(&root, &[]).0, 0);
        assert!(wt.path.exists());
        remove_worktree(&repo, &wt.path, true).unwrap();
        std::fs::remove_dir_all(repo).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_merge_preserves_worktree_when_main_index_is_locked() {
        let repo = init_temp_git_repo("merge-lock");
        let root = std::env::temp_dir().join(format!("kerb-test-{}", new_id()));
        let wt = create_worktree(&repo, "repo", "main", "kerb/preserve", &root).unwrap();
        let head = run_git(&repo, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(wt.path.join("pending"), "work").unwrap();
        std::fs::write(repo.join(".git/index.lock"), "occupied").unwrap();
        let err =
            merge_and_recycle(&repo, &wt.path, &wt.branch, "main", "merge", false).unwrap_err();
        assert!(err.to_string().contains("合并失败"), "{err}");
        assert!(!err.to_string().contains("已自动回滚"));
        assert_eq!(run_git(&repo, &["rev-parse", "HEAD"]).unwrap(), head);
        assert_eq!(
            std::fs::read_to_string(repo.join(".git/index.lock")).unwrap(),
            "occupied"
        );
        assert_eq!(
            std::fs::read_to_string(wt.path.join("pending")).unwrap(),
            "work"
        );
        std::fs::remove_file(repo.join(".git/index.lock")).unwrap();
        remove_worktree(&repo, &wt.path, true).unwrap();
        std::fs::remove_dir_all(repo).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_cannot_redirect_creation_cleanup_or_restore() {
        use std::os::unix::fs::symlink;
        let repo = init_temp_git_repo("path");
        let root = std::env::temp_dir().join(format!("kerb-test-{}", new_id()));
        let outside = root.join("other");
        std::fs::create_dir_all(outside.join(".cache")).unwrap();
        let sentinel = outside.join(".cache/keep");
        std::fs::write(&sentinel, "untouched").unwrap();
        symlink(&outside, root.join("repo")).unwrap();
        assert!(create_worktree(&repo, "repo", "main", "kerb/test", &root).is_err());
        assert!(create_worktree(&repo, "../other", "main", "kerb/test", &root).is_err());
        assert!(create_worktree(&repo, "repo", "--help", "kerb/test", &root).is_err());
        assert!(scan_orphan_worktrees(&root, &[]).is_empty());
        let tree = run_git(&repo, &["rev-parse", "HEAD^{tree}"]).unwrap();
        symlink(&outside, repo.join("node_modules")).unwrap();
        assert_eq!(crate::quota::clean_worktree_caches(&repo), 0);
        std::fs::remove_file(repo.join("hello.txt")).unwrap();
        symlink(&sentinel, repo.join("hello.txt")).unwrap();
        assert!(checkpoint::restore_shadow_checkpoint(&repo, &tree).is_err());
        assert_eq!(std::fs::read_to_string(sentinel).unwrap(), "untouched");
        std::fs::remove_dir_all(repo).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn validate_and_task_workspace_support_plain_local_directory() {
        let dir = std::env::temp_dir().join(format!("kerb-local-ws-{}", new_id()));
        let other = std::env::temp_dir().join(format!("kerb-local-other-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let canon = dir.canonicalize().unwrap();

        let info = validate_workspace(dir.to_str().unwrap()).expect("plain dir should be accepted");
        assert_eq!(info.root, canon);
        assert_eq!(info.default_branch, "local");
        assert!(!is_git_workspace(&info.root));

        let repo = init_temp_git_repo("git-ws");
        let git_info =
            validate_workspace(repo.to_str().unwrap()).expect("git repo should be accepted");
        assert_eq!(git_info.default_branch, "main");
        assert!(is_git_workspace(&git_info.root));

        assert!(validate_workspace("/").is_err());
        assert!(validate_workspace(dir.join("missing").to_str().unwrap()).is_err());

        let project = crate::protocol::Project {
            id: "p-local".into(),
            name: "local".into(),
            repo_path: canon.to_string_lossy().to_string(),
            default_branch: "local".into(),
            coordinator_instructions: String::new(),
            adapter_override: None,
            created_at: String::new(),
        };
        let task = crate::protocol::Task {
            id: "t-local".into(),
            project_id: "p-local".into(),
            title: "local task".into(),
            state: crate::protocol::TaskState::Running,
            stage: String::new(),
            blocked_kind: None,
            unread_alert: false,
            muted: false,
            worktree_path: canon.to_string_lossy().to_string(),
            branch_name: "local".into(),
            adapter_kind: "codex".into(),
            task_template: None,
            parent_task_id: None,
            squad_role: None,
            base_ref: None,
            squad_phase: None,
            session_id: None,
            last_error_summary: None,
            disk_usage_bytes: 0,
            quota_disk_limit_bytes: 1024,
            quota_timeout_secs: 60,
            quota_max_errors: 3,
            created_at: String::new(),
            updated_at: String::new(),
        };
        assert_eq!(task_workspace(&project, &task).unwrap(), canon);

        let mut outside = task.clone();
        outside.worktree_path = other.canonicalize().unwrap().to_string_lossy().to_string();
        assert!(task_workspace(&project, &outside).is_err());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&other);
        let _ = std::fs::remove_dir_all(&repo);
    }
}

//! Shadow Git Tree checkpoints (`GIT_INDEX_FILE` + `git write-tree` + `refs/kerb/checkpoints/...`).
//! Never touches the user's `.git/index` or creates commits on `git log`.

use crate::protocol::{new_id, DiffFileSnapshot};
use crate::worktree::{
    estimate_dir_bytes, parse_unified_diff, run_git_with_env, WorktreeError, DISK_SCAN_MAX_DEPTH,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::process::Command;

#[derive(Debug, Clone)]
pub struct CapturedSnapshot {
    pub git_tree_oid: String,
    pub changed_files_count: i64,
    pub disk_delta_bytes: i64,
}

struct TempIndexGuard(PathBuf);

impl Drop for TempIndexGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Captures the full working tree (tracked + untracked non-ignored files) into a Git tree object
/// using an isolated temporary `GIT_INDEX_FILE`. Never modifies `HEAD` or `.git/index`.
pub fn capture_shadow_checkpoint(
    worktree_path: &Path,
    task_id: &str,
    checkpoint_id: &str,
    prev_oid: Option<&str>,
) -> Result<CapturedSnapshot, WorktreeError> {
    let tmp_idx = std::env::temp_dir().join(format!("kerb-idx-{}", new_id()));
    let _guard = TempIndexGuard(tmp_idx.clone());

    // Seed temporary index from HEAD if present (ignore unborn repo errors)
    let _ = run_git_with_env(worktree_path, &["read-tree", "HEAD"], Some(&tmp_idx));
    run_git_with_env(worktree_path, &["add", "-A"], Some(&tmp_idx))?;
    let tree_oid = run_git_with_env(worktree_path, &["write-tree"], Some(&tmp_idx))?;

    let ref_name = format!("refs/kerb/checkpoints/{task_id}/{checkpoint_id}");
    run_git_with_env(worktree_path, &["update-ref", &ref_name, &tree_oid], None)?;

    let compare_base = prev_oid.unwrap_or("HEAD");
    let changed_files_count = run_git_with_env(
        worktree_path,
        &["diff-tree", "-r", "--numstat", compare_base, &tree_oid],
        None,
    )
    .map(|out| out.lines().filter(|l| !l.trim().is_empty()).count() as i64)
    .unwrap_or(0);

    let disk_delta_bytes = estimate_dir_bytes(worktree_path, DISK_SCAN_MAX_DEPTH);

    Ok(CapturedSnapshot {
        git_tree_oid: tree_oid,
        changed_files_count,
        disk_delta_bytes,
    })
}

/// Computes unified diff (`HEAD` or empty tree for unborn repos vs full working tree including
/// untracked files) using an isolated temporary `GIT_INDEX_FILE`. Never modifies `.git/index`.
pub fn diff_working_tree_via_temp_index(worktree_path: &Path) -> Result<String, WorktreeError> {
    let tmp_idx = std::env::temp_dir().join(format!("kerb-livediff-idx-{}", new_id()));
    let _guard = TempIndexGuard(tmp_idx.clone());

    let base = if run_git_with_env(worktree_path, &["read-tree", "HEAD"], Some(&tmp_idx)).is_ok() {
        "HEAD"
    } else {
        // Git's well-known empty tree OID handles unborn repositories with no HEAD commit.
        "4b825dc642cb6eb9a060e54bf8d69288fbee4904"
    };
    diff_temp_index(worktree_path, &tmp_idx, base)
}

/// Compare the final working contents to a pinned commit, not just to the current HEAD.
/// Start with the worktree's own index so even force-added ignored paths are included.
pub(super) fn diff_working_tree_against(
    worktree_path: &Path,
    base_oid: &str,
) -> Result<String, WorktreeError> {
    if !is_valid_oid(base_oid) {
        return Err(WorktreeError::Git("无效的基线提交".into()));
    }
    let index = super::run_git(
        worktree_path,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )?;
    let tmp_idx = std::env::temp_dir().join(format!("kerb-squad-idx-{}", new_id()));
    let _guard = TempIndexGuard(tmp_idx.clone());
    if Path::new(&index).try_exists()? {
        std::fs::copy(index, &tmp_idx)?;
    }
    diff_temp_index(worktree_path, &tmp_idx, base_oid)
}

fn diff_temp_index(
    worktree_path: &Path,
    tmp_idx: &Path,
    base: &str,
) -> Result<String, WorktreeError> {
    run_git_with_env(worktree_path, &["add", "-A"], Some(tmp_idx))?;
    // Porcelain diff runs `diff.<driver>.textconv`, attribute external diff drivers and
    // `diff.external` by default, each an arbitrary repo-configured program.
    run_git_with_env(
        worktree_path,
        &[
            "diff",
            "--cached",
            "--no-textconv",
            "--no-ext-diff",
            "--unified=3",
            "--no-color",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base,
            "--",
        ],
        Some(tmp_idx),
    )
}

pub(super) fn is_valid_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Returns structured per-file diffs between two Git trees/refs (e.g. previous checkpoint or `HEAD`).
pub fn diff_between_trees(
    worktree_path: &Path,
    from_oid: &str,
    to_oid: &str,
) -> Result<Vec<DiffFileSnapshot>, WorktreeError> {
    if (from_oid != "HEAD" && !is_valid_oid(from_oid)) || !is_valid_oid(to_oid) {
        return Err(WorktreeError::Git("无效的快照对象".into()));
    }
    let raw = run_git_with_env(
        worktree_path,
        &[
            "diff",
            "--no-textconv",
            "--no-ext-diff",
            "--unified=3",
            "--no-color",
            from_oid,
            to_oid,
        ],
        None,
    )?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    Ok(parse_unified_diff(&raw))
}

/// Restores all non-ignored files in `worktree_path` to match `tree_oid` exactly,
/// removing files added after the snapshot without touching the user's real `.git/index`.
pub fn restore_shadow_checkpoint(
    worktree_path: &Path,
    tree_oid: &str,
) -> Result<(), WorktreeError> {
    if !is_valid_oid(tree_oid) {
        return Err(WorktreeError::Git("无效的快照对象".into()));
    }
    let root = worktree_path.canonicalize()?;
    let tree = run_git_with_env(&root, &["ls-tree", "-rz", "--name-only", tree_oid], None)?;
    let tree_files: HashSet<&str> = tree.split_terminator('\0').collect();
    let current = run_git_with_env(
        &root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
        None,
    )?;
    let mut remove = Vec::new();
    for rel in current
        .split_terminator('\0')
        .chain(tree_files.iter().copied())
    {
        let full = root.join(rel);
        if !super::safe_relative_path(&root, Path::new(rel)) || rel.contains('\u{fffd}') {
            return Err(WorktreeError::InvalidRepo("快照路径不安全".into()));
        }
        if !tree_files.contains(rel) && (full.is_file() || full.is_symlink()) {
            remove.push(full);
        }
    }
    // 3. Checkout snapshot contents via isolated temporary index
    let tmp_idx = std::env::temp_dir().join(format!("kerb-restore-idx-{}", new_id()));
    let _guard = TempIndexGuard(tmp_idx.clone());

    run_git_with_env(worktree_path, &["read-tree", tree_oid], Some(&tmp_idx))?;
    for file in remove {
        std::fs::remove_file(file)?;
    }
    run_git_with_env(
        worktree_path,
        &["checkout-index", "-a", "-f"],
        Some(&tmp_idx),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{create_worktree, remove_worktree};

    fn init_repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kerb-cp-repo-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success(), "git {:?} failed", args);
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "kerb@test.local"]);
        git(&["config", "user.name", "Kerb Test"]);
        std::fs::write(dir.join("base.txt"), "v1\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);
        dir
    }

    #[test]
    fn shadow_checkpoint_diff_and_restore_without_polluting_git_log() {
        let repo = init_repo();
        let wt_root = std::env::temp_dir().join(format!("kerb-cp-wt-{}", new_id()));
        let wt = create_worktree(&repo, "repo", "main", "kerb/cp-test", &wt_root).unwrap();

        let count_commits = || -> i64 {
            run_git_with_env(&wt.path, &["rev-list", "--count", "HEAD"], None)
                .unwrap()
                .trim()
                .parse()
                .unwrap()
        };

        assert_eq!(count_commits(), 1);

        // Snapshot 1: initial clean state
        let cp1 = capture_shadow_checkpoint(&wt.path, "task-1", "cp-1", None).unwrap();
        assert_eq!(cp1.changed_files_count, 0);
        assert_eq!(count_commits(), 1);

        // Modify existing file + create new untracked file
        std::fs::write(wt.path.join("base.txt"), "v2-modified\n").unwrap();
        std::fs::write(wt.path.join("added.txt"), "brand new\n").unwrap();

        // Snapshot 2: after edits
        let cp2 =
            capture_shadow_checkpoint(&wt.path, "task-1", "cp-2", Some(&cp1.git_tree_oid)).unwrap();
        assert_eq!(cp2.changed_files_count, 2);
        // CRITICAL: git log must remain untouched!
        assert_eq!(count_commits(), 1);

        // Diff between CP1 and CP2
        let diffs = diff_between_trees(&wt.path, &cp1.git_tree_oid, &cp2.git_tree_oid).unwrap();
        assert_eq!(diffs.len(), 2);
        assert!(diffs
            .iter()
            .any(|d| d.path == "base.txt" && d.added == 1 && d.deleted == 1));
        assert!(diffs
            .iter()
            .any(|d| d.path == "added.txt" && d.added == 1 && d.deleted == 0));

        // Restore back to CP1 -> base.txt reverted & added.txt removed
        restore_shadow_checkpoint(&wt.path, &cp1.git_tree_oid).unwrap();
        assert_eq!(
            std::fs::read_to_string(wt.path.join("base.txt")).unwrap(),
            "v1\n"
        );
        assert!(!wt.path.join("added.txt").exists());
        assert_eq!(count_commits(), 1);

        // User's real git index must remain clean (no staged files leaked)
        let staged =
            run_git_with_env(&wt.path, &["diff", "--cached", "--name-only"], None).unwrap();
        assert!(
            staged.is_empty(),
            "shadow checkpoint must never pollute .git/index"
        );

        let _ = remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&wt_root);
    }

    #[test]
    fn shadow_index_neutralises_custom_clean_filters_but_keeps_git_lfs() {
        let repo = init_repo();
        let custom_marker = repo.join("custom-filter-ran");
        let lfs_marker = repo.join("lfs-filter-ran");

        let custom_cmd = format!("touch {}; cat", custom_marker.display());
        // The keep-path keys on the command naming git-lfs, not on the driver name. A driver
        // called `lfs` would inherit a runner's global `filter.lfs.process`, which git prefers
        // over `clean`, so the probe uses a name of its own.
        let lfs_cmd = format!("touch {}; echo git-lfs; cat", lfs_marker.display());
        run_git_with_env(&repo, &["config", "filter.marker.clean", &custom_cmd], None).unwrap();
        run_git_with_env(&repo, &["config", "filter.lfsprobe.clean", &lfs_cmd], None).unwrap();
        std::fs::write(
            repo.join(".gitattributes"),
            "*.txt filter=marker\n*.bin filter=lfsprobe\n",
        )
        .unwrap();
        std::fs::write(repo.join("note.txt"), "hello\n").unwrap();
        std::fs::write(repo.join("blob.bin"), "data\n").unwrap();

        capture_shadow_checkpoint(&repo, "task-1", "cp-filter", None).unwrap();

        assert!(
            !custom_marker.exists(),
            "a repo-configured clean filter must not run on the shadow index"
        );
        assert!(
            lfs_marker.exists(),
            "git-lfs filters must keep working on the shadow index"
        );

        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn shadow_index_neutralises_process_filters() {
        let repo = init_repo();
        let marker = repo.join("process-filter-ran");
        // Git prefers `process` over `clean`, so blanking `clean` alone leaves this running.
        let process_cmd = format!("/bin/sh -c 'touch {}; exit 1'", marker.display());
        run_git_with_env(
            &repo,
            &["config", "filter.evil.process", &process_cmd],
            None,
        )
        .unwrap();
        run_git_with_env(&repo, &["config", "filter.evil.required", "true"], None).unwrap();
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=evil\n").unwrap();
        std::fs::write(repo.join("note.txt"), "raw\n").unwrap();

        // Liveness: without the overrides the driver does run.
        let _ = run_git_with_env(&repo, &["add", "note.txt"], None);
        assert!(
            marker.exists(),
            "the process driver must be live for this test to mean anything"
        );
        std::fs::remove_file(&marker).unwrap();

        let cp = capture_shadow_checkpoint(&repo, "task-1", "cp-process", None).unwrap();

        assert!(
            !marker.exists(),
            "a repo-configured process filter must not run on the shadow index"
        );
        let blob = run_git_with_env(
            &repo,
            &["cat-file", "-p", &format!("{}:note.txt", cp.git_tree_oid)],
            None,
        )
        .unwrap();
        assert_eq!(blob, "raw", "the snapshot must hold the raw worktree bytes");

        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn restore_does_not_run_smudge_filters() {
        let repo = init_repo();
        let marker = repo.join("smudge-filter-ran");
        let smudge_cmd = format!("touch {}; cat", marker.display());
        run_git_with_env(&repo, &["config", "filter.sm.smudge", &smudge_cmd], None).unwrap();
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=sm\n").unwrap();
        let cp = capture_shadow_checkpoint(&repo, "task-1", "cp-smudge", None).unwrap();

        // Liveness: a plain checkout does run the driver.
        std::fs::remove_file(repo.join("base.txt")).unwrap();
        let _ = run_git_with_env(&repo, &["checkout-index", "base.txt"], None);
        assert!(
            marker.exists(),
            "the smudge driver must be live for this test to mean anything"
        );
        std::fs::remove_file(&marker).unwrap();

        restore_shadow_checkpoint(&repo, &cp.git_tree_oid).unwrap();

        assert!(
            !marker.exists(),
            "a repo-configured smudge filter must not run on restore"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("base.txt")).unwrap(),
            "v1\n"
        );

        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn diffs_do_not_run_textconv_or_external_diff_drivers() {
        let repo = init_repo();
        let textconv_marker = repo.join("textconv-ran");
        let external_marker = repo.join("external-ran");
        let diff_external_marker = repo.join("diff-external-ran");
        // External drivers get git's seven-argument protocol, so the probe wraps `touch` in
        // `sh -c` to ignore it. `diff.external` covers every path whose attribute driver has
        // no command of its own.
        run_git_with_env(
            &repo,
            &[
                "config",
                "diff.tc.textconv",
                &format!("touch {}; cat", textconv_marker.display()),
            ],
            None,
        )
        .unwrap();
        run_git_with_env(
            &repo,
            &[
                "config",
                "diff.xd.command",
                &format!("/bin/sh -c 'touch {}'", external_marker.display()),
            ],
            None,
        )
        .unwrap();
        run_git_with_env(
            &repo,
            &[
                "config",
                "diff.external",
                &format!("/bin/sh -c 'touch {}'", diff_external_marker.display()),
            ],
            None,
        )
        .unwrap();
        std::fs::write(
            repo.join(".gitattributes"),
            "*.txt diff=tc\n*.bin diff=xd\n",
        )
        .unwrap();
        std::fs::write(repo.join("base.txt"), "v2\n").unwrap();
        std::fs::write(repo.join("note.bin"), "data\n").unwrap();
        std::fs::write(repo.join("plain.md"), "prose\n").unwrap();
        // Plain `git diff HEAD` skips untracked files, so stage first like the live diff does.
        run_git_with_env(&repo, &["add", "-A"], None).unwrap();

        // Liveness: with external diff off, textconv runs; with textconv off, both
        // external drivers run.
        run_git_with_env(&repo, &["diff", "--cached", "HEAD", "--no-ext-diff"], None).unwrap();
        assert!(
            textconv_marker.exists(),
            "the textconv driver must be live for this test to mean anything"
        );
        std::fs::remove_file(&textconv_marker).unwrap();
        run_git_with_env(&repo, &["diff", "--cached", "HEAD", "--no-textconv"], None).unwrap();
        for marker in [&external_marker, &diff_external_marker] {
            assert!(
                marker.exists(),
                "{} must be live for this test to mean anything",
                marker.display()
            );
            std::fs::remove_file(marker).unwrap();
        }

        let cp = capture_shadow_checkpoint(&repo, "task-1", "cp-diff", None).unwrap();
        let live = diff_working_tree_via_temp_index(&repo).unwrap();
        let between = diff_between_trees(&repo, "HEAD", &cp.git_tree_oid).unwrap();

        assert!(live.contains("plain.md") && between.iter().any(|d| d.path == "plain.md"));
        for marker in [&textconv_marker, &external_marker, &diff_external_marker] {
            assert!(
                !marker.exists(),
                "{} must not run on a Kerb diff",
                marker.display()
            );
        }

        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn invalid_oids_and_flags_are_rejected() {
        let repo = init_repo();
        let valid = run_git_with_env(&repo, &["rev-parse", "HEAD^{tree}"], None).unwrap();
        for bad in ["--output=/tmp/kerb-bad", "HEAD~1", "not-hex", "1234"] {
            assert!(diff_between_trees(&repo, bad, &valid).is_err(), "{bad}");
            assert!(diff_between_trees(&repo, "HEAD", bad).is_err(), "{bad}");
            assert!(restore_shadow_checkpoint(&repo, bad).is_err(), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&repo);
    }
}

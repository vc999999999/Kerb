//! Real Git relay between isolated squad worktrees; no agent runtime required.
use kerb_lib::protocol::new_id;
use kerb_lib::worktree::{
    create_worktree_with_setup, squad_clean_head, squad_integrate, squad_snapshot, WorktreeInfo,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim_end().to_owned()
}

fn commit(wt: &Path, path: &str, text: &str) -> String {
    fs::write(wt.join(path), text).unwrap();
    git(wt, &["add", "--", path]);
    git(wt, &["commit", "-m", path]);
    git(wt, &["rev-parse", "HEAD"])
}

struct Fixture {
    root: PathBuf,
    repo: PathBuf,
    base: String,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("kerb-squad-{}", new_id()));
        let repo = root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["config", "user.name", "Kerb Test"]);
        git(&repo, &["config", "user.email", "test@kerb.local"]);
        let base = commit(&repo, "shared.txt", "base\n");
        Self { root, repo, base }
    }

    fn checkout(&self, base_ref: &str, branch: &str) -> WorktreeInfo {
        create_worktree_with_setup(
            &self.repo,
            "repo",
            base_ref,
            branch,
            &self.root.join("worktrees"),
            None,
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn branch_relay_preserves_commits_and_reports_one_real_cumulative_patch() {
    let f = Fixture::new();
    let a = f.checkout("main", "kerb/a");
    let a_oid = commit(&a.path, "a.txt", "from A\n");
    git(&f.repo, &["tag", &a.branch, &f.base]);
    let b = f.checkout(&a.branch, "kerb/b");
    assert_eq!(b.base_commit, a_oid);
    assert_eq!(squad_clean_head(&b.path).unwrap(), a_oid);
    assert_eq!(
        fs::read_to_string(b.path.join("a.txt")).unwrap(),
        "from A\n"
    );
    let b_oid = commit(&b.path, "b.txt", "from B\n");
    let (_, relay_diff) = squad_snapshot(&b.path, &a.branch).unwrap();
    assert_eq!(relay_diff.diff_files.len(), 1);
    assert_eq!(relay_diff.diff_files[0].path, "b.txt");
    assert!(relay_diff.diff_files[0]
        .lines
        .iter()
        .any(|l| l.text == "+from B"));

    fs::write(b.path.join("shared.txt"), "staged\n").unwrap();
    git(&b.path, &["add", "shared.txt"]);
    fs::write(b.path.join("shared.txt"), "final\n").unwrap();
    fs::write(b.path.join("new.txt"), "untracked\n").unwrap();
    let before = git(&b.path, &["diff", "--cached"]);
    let (head, patch) = squad_snapshot(&b.path, &f.base).unwrap();
    assert_eq!(head, b_oid);
    assert_eq!(patch.changed_files.len(), 4);
    for (file, line) in [
        ("a.txt", "+from A"),
        ("b.txt", "+from B"),
        ("new.txt", "+untracked"),
        ("shared.txt", "+final"),
    ] {
        let diff = patch.diff_files.iter().find(|d| d.path == file).unwrap();
        assert!(diff.lines.iter().any(|l| l.text == line), "{file}");
    }
    assert_eq!(git(&b.path, &["diff", "--cached"]), before);
    assert!(squad_clean_head(&b.path).is_err());
    assert_eq!(squad_clean_head(&f.repo).unwrap(), f.base);
}

#[test]
fn lead_fast_forwards_merges_independent_commits_and_aborts_conflicts() {
    let f = Fixture::new();
    let lead = f.checkout(&f.base, "kerb/lead");
    let a = f.checkout(&f.base, "kerb/a");
    let b = f.checkout(&f.base, "kerb/b");
    let first = commit(&a.path, "shared.txt", "from A\n");
    let second = commit(&b.path, "b.txt", "from B\n");
    fs::write(f.repo.join("shared.txt"), "user edit\n").unwrap();
    squad_integrate(&lead.path, &first).unwrap();
    assert_eq!(squad_clean_head(&lead.path).unwrap(), first);
    squad_integrate(&lead.path, &second).unwrap();
    let merged = squad_clean_head(&lead.path).unwrap();
    assert_eq!(
        git(&lead.path, &["show", "-s", "--format=%P"]),
        format!("{first} {second}")
    );
    let conflict = commit(&b.path, "shared.txt", "conflicting\n");
    assert!(squad_integrate(&lead.path, &conflict).is_err());
    assert_eq!(squad_clean_head(&lead.path).unwrap(), merged);
    assert_eq!(
        fs::read_to_string(lead.path.join("shared.txt")).unwrap(),
        "from A\n"
    );
    squad_integrate(&lead.path, &second).expect("no merge should remain in progress");
    assert_eq!(git(&f.repo, &["rev-parse", "HEAD"]), f.base);
    assert_eq!(
        fs::read_to_string(f.repo.join("shared.txt")).unwrap(),
        "user edit\n"
    );
    assert!(!f.repo.join("b.txt").exists());
}

#[test]
fn reject_bad_refs_dirty_or_non_isolated_targets() {
    let f = Fixture::new();
    let lead = f.checkout("main", "kerb/lead");
    let a = f.checkout("main", "kerb/a");
    let oid = commit(&a.path, "a.txt", "from A\n");
    assert!(squad_integrate(&f.repo, &oid).is_err());
    assert!(squad_clean_head(&f.root).is_err());
    assert!(squad_snapshot(&lead.path, "--help").is_err());
    assert!(squad_integrate(&lead.path, "--abort").is_err());
    assert!(create_worktree_with_setup(
        &f.repo,
        "repo",
        "--help",
        "kerb/bad",
        &f.root.join("worktrees"),
        None,
    )
    .is_err());
    // Even a clean-looking, in-progress merge belongs to its initiator.
    git(
        &lead.path,
        &["merge", "--no-ff", "--no-commit", "-s", "ours", &oid],
    );
    assert!(squad_integrate(&lead.path, &oid).is_err());
    assert_eq!(git(&lead.path, &["rev-parse", "MERGE_HEAD"]), oid);
    git(&lead.path, &["merge", "--abort"]);
    git(&lead.path, &["config", "status.showUntrackedFiles", "no"]);
    fs::write(lead.path.join("local.txt"), "pending\n").unwrap();
    assert!(squad_clean_head(&lead.path).is_err());
    assert!(squad_integrate(&lead.path, &oid).is_err());
    assert_eq!(git(&lead.path, &["rev-parse", "HEAD"]), f.base);
    assert_eq!(squad_clean_head(&f.repo).unwrap(), f.base);
}

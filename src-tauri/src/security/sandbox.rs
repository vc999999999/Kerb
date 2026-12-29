//! Dependency cache reuse environment injection and optional macOS `sandbox-exec` wrapping.

use crate::worktree::expand_tilde;
use std::path::{Path, PathBuf};

fn sanitize_cache_key(raw: &str) -> String {
    let key: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect();
    if key.is_empty() {
        "shared".to_string()
    } else {
        key
    }
}

/// Builds a safe, deduplicated `PATH` for spawned CLI processes so GUI launches on macOS
/// (which start with `/usr/bin:/bin`) still find `node`, Homebrew binaries, and user shims.
pub fn build_runtime_path(binary: Option<&Path>) -> String {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut push_unique = |dir: PathBuf, require_exists: bool| {
        if dir.as_os_str().is_empty() {
            return;
        }
        if require_exists && !dir.is_dir() {
            return;
        }
        if !dirs.iter().any(|existing| existing == &dir) {
            dirs.push(dir);
        }
    };

    if let Some(parent) = binary.and_then(|p| p.parent()) {
        push_unique(parent.to_path_buf(), false);
    }
    for home_rel in [
        "~/.opencode/bin",
        "~/.local/bin",
        "~/.npm-global/bin",
        "~/.bun/bin",
        "~/.cargo/bin",
    ] {
        push_unique(expand_tilde(home_rel), true);
    }
    // Pick the newest nvm Node bin directory if present
    let nvm_versions = expand_tilde("~/.nvm/versions/node");
    if let Ok(entries) = std::fs::read_dir(&nvm_versions) {
        let mut bins: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("bin"))
            .filter(|p| p.is_dir())
            .collect();
        bins.sort();
        if let Some(latest) = bins.pop() {
            push_unique(latest, false);
        }
    }
    for sys_dir in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"] {
        push_unique(PathBuf::from(sys_dir), true);
    }
    if let Some(existing) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&existing) {
            push_unique(dir, false);
        }
    }
    push_unique(PathBuf::from("/usr/bin"), false);
    push_unique(PathBuf::from("/bin"), false);

    std::env::join_paths(dirs)
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|_| "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin".to_string())
}

/// Builds the full child environment: always sets a GUI-safe `PATH`, plus optional shared caches.
pub fn build_spawn_env(
    binary: &Path,
    worktree_path: &Path,
    project_id: &str,
    share_caches: bool,
    cargo_strategy: &str,
) -> Vec<(String, String)> {
    let mut env =
        build_cache_env_for_project(worktree_path, project_id, share_caches, cargo_strategy);
    env.push(("PATH".to_string(), build_runtime_path(Some(binary))));
    env
}

/// Detects package ecosystems in `worktree_path` and returns shared cache env vars
/// according to `cargo_strategy` (`"shared"` per-project vs `"isolated"`).
pub fn build_cache_env_for_project(
    worktree_path: &Path,
    project_id: &str,
    share_caches: bool,
    cargo_strategy: &str,
) -> Vec<(String, String)> {
    if !share_caches {
        return Vec::new();
    }
    let mut env = Vec::new();

    if cargo_strategy != "isolated"
        && (worktree_path.join("Cargo.toml").exists()
            || worktree_path.join("src-tauri/Cargo.toml").exists())
    {
        let key = sanitize_cache_key(project_id);
        let shared_target = expand_tilde(&format!("~/.kerb/caches/cargo-target/{key}"));
        let _ = std::fs::create_dir_all(&shared_target);
        env.push((
            "CARGO_TARGET_DIR".to_string(),
            shared_target.to_string_lossy().to_string(),
        ));
    }

    if worktree_path.join("pnpm-lock.yaml").exists() {
        let store_dir = std::env::var("PNPM_STORE_DIR")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let d = expand_tilde("~/.kerb/caches/pnpm-store");
                let _ = std::fs::create_dir_all(&d);
                d
            });
        let store_str = store_dir.to_string_lossy().to_string();
        env.push(("PNPM_STORE_DIR".to_string(), store_str.clone()));
        env.push(("pnpm_config_store_dir".to_string(), store_str));
    }

    if worktree_path.join("uv.lock").exists() || worktree_path.join("pyproject.toml").exists() {
        let uv_cache = expand_tilde("~/.kerb/caches/uv-cache");
        let _ = std::fs::create_dir_all(&uv_cache);
        env.push((
            "UV_CACHE_DIR".to_string(),
            uv_cache.to_string_lossy().to_string(),
        ));
        env.push(("UV_LINK_MODE".to_string(), "hardlink".to_string()));
    }

    env
}

/// Backward-compatible wrapper using default shared cache strategy.
pub fn build_cache_env(worktree_path: &Path, enabled: bool) -> Vec<(String, String)> {
    build_cache_env_for_project(worktree_path, "shared", enabled, "shared")
}

/// Builds a minimal macOS Seatbelt profile that preserves safe reads while denying writes
/// under `/Users` (and general paths) except the task's Worktree, caches, and temp dirs.
pub fn build_macos_seatbelt_profile(worktree_path: &Path) -> String {
    let wt = std::fs::canonicalize(worktree_path).unwrap_or_else(|_| worktree_path.to_path_buf());
    let wt_esc = wt
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let kerb_home = expand_tilde("~/.kerb/caches");
    let kerb_esc = kerb_home
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let opencode_home = expand_tilde("~/.opencode");
    let oc_esc = opencode_home
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");

    format!(
        "(version 1)\n\
         (allow default)\n\
         (deny file-write*)\n\
         (allow file-write*\n\
           (subpath \"{wt_esc}\")\n\
           (subpath \"{kerb_esc}\")\n\
           (subpath \"{oc_esc}\")\n\
           (subpath \"/tmp\")\n\
           (subpath \"/private/tmp\")\n\
           (subpath \"/var/folders\")\n\
           (subpath \"/private/var/folders\")\n\
           (literal \"/dev/null\")\n\
           (literal \"/dev/tty\"))\n"
    )
}

/// Wraps `(program, args)` in `/usr/bin/sandbox-exec` on macOS when enabled and available.
pub fn wrap_with_macos_sandbox(
    program: PathBuf,
    args: Vec<String>,
    worktree_path: &Path,
    enabled: bool,
) -> (PathBuf, Vec<String>) {
    if !enabled || !cfg!(target_os = "macos") {
        return (program, args);
    }
    let sandbox_bin = PathBuf::from("/usr/bin/sandbox-exec");
    let profile = build_macos_seatbelt_profile(worktree_path);
    let mut wrapped = vec![
        "-p".to_string(),
        profile,
        program.to_string_lossy().to_string(),
    ];
    wrapped.extend(args);
    (sandbox_bin, wrapped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_id;

    #[test]
    fn cache_env_and_seatbelt_profile_generation() {
        let dir = std::env::temp_dir().join(format!("kerb-sbx-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        std::fs::write(dir.join("pnpm-lock.yaml"), "lockfileVersion: '9.0'\n").unwrap();
        std::fs::write(dir.join("uv.lock"), "").unwrap();

        let env = build_cache_env_for_project(&dir, "proj-alpha", true, "shared");
        let cargo_dir = env
            .iter()
            .find(|(k, _)| k == "CARGO_TARGET_DIR")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert!(cargo_dir.ends_with("cargo-target/proj-alpha"));
        assert!(env.iter().any(|(k, _)| k == "PNPM_STORE_DIR"));
        assert!(env.iter().any(|(k, _)| k == "pnpm_config_store_dir"));
        assert!(env.iter().any(|(k, _)| k == "UV_CACHE_DIR"));
        assert!(env
            .iter()
            .any(|(k, v)| k == "UV_LINK_MODE" && v == "hardlink"));

        let isolated = build_cache_env_for_project(&dir, "proj-alpha", true, "isolated");
        assert!(!isolated.iter().any(|(k, _)| k == "CARGO_TARGET_DIR"));
        assert!(build_cache_env(&dir, false).is_empty());

        let profile = build_macos_seatbelt_profile(&dir);
        assert!(profile.contains("(deny file-write*)"));
        assert!(profile.contains(&dir.file_name().unwrap().to_string_lossy().to_string()));

        let fake_bin = dir.join("codex");
        let rt_path = build_runtime_path(Some(&fake_bin));
        let parts: Vec<&str> = rt_path.split(':').collect();
        assert_eq!(parts[0], dir.to_string_lossy().as_ref());
        assert!(parts.contains(&"/usr/bin"));
        assert!(parts.contains(&"/bin"));
        // No duplicates
        let unique: std::collections::HashSet<&str> = parts.iter().copied().collect();
        assert_eq!(parts.len(), unique.len());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

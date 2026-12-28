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

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Pure domain primitives for Harness DNA (zero database or I/O dependencies):
//! - Rule-kind validation & immutable safety floor
//! - Canonical shell command fingerprinting & scope classification
//! - Bounded single-line & tail text helpers

use crate::security::vault_guard;
use std::path::Path;

pub const VALID_RULE_KINDS: &[&str] = &[
    "guard_allow",
    "guard_deny",
    "verify_gate",
    "pitfall",
    "route_pref",
];

pub fn validate_kind(kind: &str) -> Result<&str, String> {
    let trimmed = kind.trim();
    if VALID_RULE_KINDS.contains(&trimmed) {
        Ok(trimmed)
    } else {
        Err(format!("不支持的 Harness DNA 规则类型: {trimmed}"))
    }
}

/// Immutable safety floor: `guard_allow` rules or proposals may NEVER match these patterns.
pub fn is_safety_floor_pattern(pattern: &str) -> bool {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return true;
    }
    let low = trimmed.to_ascii_lowercase();
    if ["cmd:", "secret:", "escape:", "sql:"]
        .iter()
        .any(|p| low.starts_with(p))
    {
        return true;
    }
    let floor_root = Path::new("/tmp/kerb-floor");
    let paths = [trimmed.to_string()];
    vault_guard::inspect_tool_call("bash", Some(trimmed), &paths, floor_root).is_some()
        || vault_guard::inspect_tool_call("write", None, &paths, floor_root).is_some()
}

/// Normalizes a shell command string into a concise 1–3 token canonical fingerprint
/// (e.g. `CI=1 /opt/homebrew/bin/pnpm test --watch` -> `pnpm test`).
pub fn normalize_command_fingerprint(raw: &str) -> Option<String> {
    let unwrapped = raw.trim().trim_matches(['\'', '"']).trim();
    let tokens: Vec<&str> = unwrapped.split_whitespace().collect();
    let first_cmd = tokens.iter().position(|tok| {
        !matches!(
            tok.split_once('='),
            Some((k, _)) if !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        )
    })?;
    fn strip_tok(s: &str) -> &str {
        s.trim_matches(['\'', '"', '`'])
    }
    let rest = &tokens[first_cmd..];
    let bin = strip_tok(rest[0]);
    let bin = bin.rsplit('/').next().unwrap_or(bin).to_ascii_lowercase();
    if bin.is_empty() {
        return None;
    }
    let mut parts = vec![bin];
    if let Some(sub) = rest
        .get(1)
        .map(|s| strip_tok(s))
        .filter(|s| !s.is_empty() && !s.starts_with('-'))
    {
        let sub_low = sub.to_ascii_lowercase();
        let takes_third = matches!(sub_low.as_str(), "run" | "exec");
        parts.push(sub_low);
        if takes_third {
            if let Some(sub2) = rest
                .get(2)
                .map(|s| strip_tok(s))
                .filter(|s| !s.is_empty() && !s.starts_with('-'))
            {
                parts.push(sub2.to_ascii_lowercase());
            }
        }
    }
    let fp = parts.join(" ");
    (fp.chars().count() >= 2).then_some(fp)
}

/// Deterministic scope classifier: changed paths take precedence, falling back to prompt keywords.
pub fn classify_scope(prompt: &str, changed_paths: &[String]) -> String {
    if !changed_paths.is_empty() {
        let (mut rust, mut frontend, mut tests, mut docs) = (0usize, 0usize, 0usize, 0usize);
        for raw in changed_paths {
            let p = raw.to_ascii_lowercase();
            if p.contains("tests/")
                || p.contains("_test.")
                || p.contains(".spec.")
                || p.contains(".test.")
            {
                tests += 1;
            } else if p.starts_with("src-tauri/") || p.ends_with(".rs") || p.ends_with("cargo.toml")
            {
                rust += 1;
            } else if p.ends_with(".tsx")
                || p.ends_with(".jsx")
                || p.ends_with(".css")
                || p.ends_with(".scss")
                || p.ends_with(".html")
                || p.starts_with("src/components/")
            {
                frontend += 1;
            } else if p.ends_with(".md") || p.starts_with("docs/") {
                docs += 1;
            }
        }
        if let Some((tag, count)) = [
            ("rust", rust),
            ("frontend", frontend),
            ("tests", tests),
            ("docs", docs),
        ]
        .into_iter()
        .max_by_key(|(_, c)| *c)
        {
            if count > 0 {
                return tag.to_string();
            }
        }
    }

    let low = prompt.to_ascii_lowercase();
    if ["cargo", "rust", "tauri", "src-tauri", ".rs"]
        .iter()
        .any(|k| low.contains(k))
    {
        "rust"
    } else if [
        "css",
        "tsx",
        "ui",
        "component",
        "frontend",
        "前端",
        "界面",
        "样式",
    ]
    .iter()
    .any(|k| low.contains(k))
    {
        "frontend"
    } else if ["test", "pytest", "playwright", "测试"]
        .iter()
        .any(|k| low.contains(k))
    {
        "tests"
    } else if ["readme", "docs", ".md", "文档"]
        .iter()
        .any(|k| low.contains(k))
    {
        "docs"
    } else {
        "general"
    }
    .to_string()
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    let clean = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.chars().count() <= max_chars {
        clean
    } else {
        let mut out: String = clean.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn tail_chars(input: &str, max_chars: usize) -> String {
    let trimmed = input.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        return trimmed.to_string();
    }
    let mut out = String::from("…\n");
    out.extend(trimmed.chars().skip(count.saturating_sub(max_chars)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_fingerprint_normalizes_paths_and_env() {
        assert_eq!(
            normalize_command_fingerprint("CI=1 /opt/homebrew/bin/pnpm test --watch").as_deref(),
            Some("pnpm test")
        );
        assert_eq!(
            normalize_command_fingerprint("npm run build").as_deref(),
            Some("npm run build")
        );
        assert_eq!(
            normalize_command_fingerprint("cargo check --all-targets").as_deref(),
            Some("cargo check")
        );
    }

    #[test]
    fn classify_scope_prefers_paths_then_keywords() {
        assert_eq!(
            classify_scope("update ui", &["src-tauri/src/lib.rs".into()]),
            "rust"
        );
        assert_eq!(classify_scope("调整前端样式", &[]), "frontend");
        assert_eq!(classify_scope("write readme docs", &[]), "docs");
        assert_eq!(classify_scope("refactor helper", &[]), "general");
    }
}

//! Quota-as-Attention budget limits, runtime circuit breaker tracker, and cache cleanup.

use crate::worktree::estimate_dir_bytes;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::Instant;

pub const DEFAULT_DISK_LIMIT_BYTES: i64 = 1024 * 1024 * 1024; // 1 GB
pub const DEFAULT_COMMAND_TIMEOUT_SECS: i64 = 600; // 10 min
pub const DEFAULT_MAX_CONSECUTIVE_ERRORS: i64 = 3;

const REBUILDABLE_CACHE_DIRS: &[&str] = &[
    "target/incremental",
    "node_modules/.cache",
    ".vite",
    ".turbo",
    ".next/cache",
    "__pycache__",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaLimits {
    pub disk_limit_bytes: i64,
    pub command_timeout_secs: i64,
    pub max_consecutive_errors: i64,
}

impl Default for QuotaLimits {
    fn default() -> Self {
        Self {
            disk_limit_bytes: DEFAULT_DISK_LIMIT_BYTES,
            command_timeout_secs: DEFAULT_COMMAND_TIMEOUT_SECS,
            max_consecutive_errors: DEFAULT_MAX_CONSECUTIVE_ERRORS,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaStatus {
    pub disk_usage_bytes: i64,
    pub disk_limit_bytes: i64,
    pub consecutive_errors: i64,
    pub exceeded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuotaBreach {
    DiskLimitExceeded {
        delta_bytes: i64,
        limit_bytes: i64,
        top_dirs: Vec<(String, i64)>,
    },
    CommandTimeout {
        tool: String,
        elapsed_secs: i64,
        limit_secs: i64,
    },
    ConsecutiveErrors {
        count: i64,
        max_errors: i64,
        summaries: Vec<String>,
    },
}

pub struct QuotaTracker {
    limits: QuotaLimits,
    baseline_bytes: i64,
    consecutive_errors: i64,
    recent_error_summaries: VecDeque<String>,
    in_flight: HashMap<String, (String, Instant)>,
    breached: bool,
}

impl QuotaTracker {
    pub fn new(limits: QuotaLimits, baseline_bytes: i64) -> Self {
        Self {
            limits,
            baseline_bytes,
            consecutive_errors: 0,
            recent_error_summaries: VecDeque::new(),
            in_flight: HashMap::new(),
            breached: false,
        }
    }

    pub fn on_tool_start(&mut self, call_id: &str, label: &str) {
        self.in_flight
            .entry(call_id.to_string())
            .or_insert_with(|| (label.to_string(), Instant::now()));
    }

    pub fn on_tool_finish(
        &mut self,
        call_id: &str,
        label: &str,
        is_error: bool,
        detail: &str,
    ) -> Option<QuotaBreach> {
        self.in_flight.remove(call_id);
        if self.breached {
            return None;
        }
        if is_error {
            self.consecutive_errors += 1;
            let text = if detail.trim().is_empty() {
                label.to_string()
            } else {
                format!("{label}: {detail}")
            };
            if self.recent_error_summaries.len() >= 5 {
                self.recent_error_summaries.pop_front();
            }
            self.recent_error_summaries.push_back(text);

            if self.limits.max_consecutive_errors > 0
                && self.consecutive_errors >= self.limits.max_consecutive_errors
            {
                self.breached = true;
                return Some(QuotaBreach::ConsecutiveErrors {
                    count: self.consecutive_errors,
                    max_errors: self.limits.max_consecutive_errors,
                    summaries: self.recent_error_summaries.iter().cloned().collect(),
                });
            }
        } else {
            self.consecutive_errors = 0;
            self.recent_error_summaries.clear();
        }
        None
    }

    pub fn check_timeout(&mut self) -> Option<QuotaBreach> {
        if self.breached || self.limits.command_timeout_secs <= 0 {
            return None;
        }
        for (label, started) in self.in_flight.values() {
            let elapsed = started.elapsed().as_secs() as i64;
            if elapsed >= self.limits.command_timeout_secs {
                self.breached = true;
                return Some(QuotaBreach::CommandTimeout {
                    tool: label.clone(),
                    elapsed_secs: elapsed,
                    limit_secs: self.limits.command_timeout_secs,
                });
            }
        }
        None
    }

    pub fn check_disk_delta(&mut self, worktree_path: &Path) -> Option<QuotaBreach> {
        if self.breached || self.limits.disk_limit_bytes <= 0 {
            return None;
        }
        let current = estimate_dir_bytes(worktree_path, 6);
        let delta = (current - self.baseline_bytes).max(0);
        if delta > self.limits.disk_limit_bytes {
            self.breached = true;
            return Some(QuotaBreach::DiskLimitExceeded {
                delta_bytes: delta,
                limit_bytes: self.limits.disk_limit_bytes,
                top_dirs: top_disk_consumers(worktree_path, 4),
            });
        }
        None
    }

    pub fn disk_limit_bytes(&self) -> i64 {
        self.limits.disk_limit_bytes
    }
}

/// Returns the largest top-level entries inside `worktree_path` (skipping `.git`).
pub fn top_disk_consumers(worktree_path: &Path, limit: usize) -> Vec<(String, i64)> {
    let Ok(entries) = std::fs::read_dir(worktree_path) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        if path.is_symlink() {
            continue;
        }
        let bytes = if path.is_dir() {
            estimate_dir_bytes(&path, 5)
        } else {
            entry.metadata().map(|m| m.len() as i64).unwrap_or(0)
        };
        if bytes > 0 {
            items.push((name, bytes));
        }
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.1));
    items.truncate(limit);
    items
}

/// Safely deletes only well-known rebuildable cache directories inside `worktree_path`.
/// Returns total reclaimed bytes.
pub fn clean_worktree_caches(worktree_path: &Path) -> i64 {
    let mut reclaimed = 0i64;
    for rel in REBUILDABLE_CACHE_DIRS {
        let dir = worktree_path.join(rel);
        if crate::worktree::safe_relative_path(worktree_path, Path::new(rel)) && dir.is_dir() {
            let bytes = estimate_dir_bytes(&dir, 6);
            if std::fs::remove_dir_all(&dir).is_ok() {
                reclaimed += bytes;
            }
        }
    }
    reclaimed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::new_id;
    use std::time::Duration;

    #[test]
    fn quota_tracker_disk_timeout_and_consecutive_errors() {
        // 1. Consecutive errors + reset on success
        let mut tracker = QuotaTracker::new(
            QuotaLimits {
                disk_limit_bytes: 1024,
                command_timeout_secs: 60,
                max_consecutive_errors: 3,
            },
            0,
        );
        assert!(tracker
            .on_tool_finish("c1", "cargo", true, "err1")
            .is_none());
        assert!(tracker
            .on_tool_finish("c2", "cargo", true, "err2")
            .is_none());
        // Success resets counter
        assert!(tracker.on_tool_finish("c3", "cargo", false, "").is_none());
        assert!(tracker.on_tool_finish("c4", "cargo", true, "e1").is_none());
        assert!(tracker.on_tool_finish("c5", "cargo", true, "e2").is_none());
        let breach = tracker
            .on_tool_finish("c6", "cargo", true, "e3")
            .expect("3rd consecutive error should trip circuit breaker");
        match breach {
            QuotaBreach::ConsecutiveErrors {
                count, summaries, ..
            } => {
                assert_eq!(count, 3);
                assert_eq!(summaries.len(), 3);
            }
            _ => panic!("unexpected breach variant"),
        }

        // 2. Command timeout
        let mut timeout_tracker = QuotaTracker::new(
            QuotaLimits {
                disk_limit_bytes: 1024 * 1024,
                command_timeout_secs: 1,
                max_consecutive_errors: 3,
            },
            0,
        );
        timeout_tracker.on_tool_start("slow-1", "cargo build");
        std::thread::sleep(Duration::from_millis(1100));
        match timeout_tracker.check_timeout().expect("should timeout") {
            QuotaBreach::CommandTimeout { tool, .. } => assert_eq!(tool, "cargo build"),
            _ => panic!("unexpected breach variant"),
        }

        // 3. Disk delta limit + cache cleanup
        let dir = std::env::temp_dir().join(format!("kerb-quota-{}", new_id()));
        std::fs::create_dir_all(dir.join("node_modules/.cache")).unwrap();
        std::fs::write(dir.join("node_modules/.cache/blob.bin"), vec![1u8; 4096]).unwrap();

        let mut disk_tracker = QuotaTracker::new(
            QuotaLimits {
                disk_limit_bytes: 1024,
                command_timeout_secs: 60,
                max_consecutive_errors: 3,
            },
            0,
        );
        match disk_tracker
            .check_disk_delta(&dir)
            .expect("should exceed disk limit")
        {
            QuotaBreach::DiskLimitExceeded {
                delta_bytes,
                top_dirs,
                ..
            } => {
                assert!(delta_bytes >= 4096);
                assert!(!top_dirs.is_empty());
            }
            _ => panic!("unexpected breach variant"),
        }

        let reclaimed = clean_worktree_caches(&dir);
        assert!(reclaimed >= 4096);
        assert!(!dir.join("node_modules/.cache").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

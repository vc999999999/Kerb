//! 3-sentence human-readable summarizer for acceptance cards and failure/blocked alerts.
//! Enforces <= 3 sentences and <= 120 characters with instant deterministic fallback
//! and an 8-second async budget wrapper.

use crate::worktree::WorktreeDiffSummary;

const MAX_ACCEPTANCE_SUMMARY_CHARS: usize = 120;

fn format_bytes_short(bytes: i64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.0} KB", (bytes as f64 / 1024.0).max(0.0))
    }
}

fn first_sentences(raw: &str, max_sentences: usize, max_chars: usize) -> String {
    let cleaned = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return String::new();
    }

    let mut out = String::new();
    let mut sentence_count = 0usize;
    for ch in cleaned.chars() {
        out.push(ch);
        if out.chars().count() >= max_chars {
            out.push('…');
            break;
        }
        if matches!(ch, '。' | '!' | '！' | '?' | '？' | '.') {
            sentence_count += 1;
            if sentence_count >= max_sentences {
                break;
            }
        }
    }
    out.trim().to_string()
}

/// Produces a crisp <=3-sentence, <=120-char summary: (1) what changed, (2) test status, (3) disk usage.
pub fn summarize_acceptance(
    diff: &WorktreeDiffSummary,
    assistant_text: &str,
    test_status: &str,
) -> String {
    let added: i64 = diff.changed_files.iter().map(|f| f.added).sum();
    let deleted: i64 = diff.changed_files.iter().map(|f| f.deleted).sum();
    let file_count = diff.changed_files.len();

    let s2 = match test_status {
        "passed" => "测试已全部通过。".to_string(),
        "failed" => "测试存在失败项。".to_string(),
        "skipped" => "已跳过测试。".to_string(),
        _ => "等待验收。".to_string(),
    };
    let s3 = format!("占盘 {}。", format_bytes_short(diff.disk_usage_bytes));

    let reserved = s2.chars().count() + s3.chars().count() + 2;
    let s1_budget = MAX_ACCEPTANCE_SUMMARY_CHARS
        .saturating_sub(reserved)
        .max(20);

    let s1 = {
        let compressed = first_sentences(assistant_text, 1, s1_budget);
        if compressed.is_empty() {
            if file_count == 0 {
                "本轮完成，无文件改动。".to_string()
            } else {
                format!("已修改 {file_count} 个文件（+{added} / -{deleted}）。")
            }
        } else {
            compressed
        }
    };

    let joined = format!("{s1} {s2} {s3}");
    if joined.chars().count() > MAX_ACCEPTANCE_SUMMARY_CHARS {
        let mut trimmed: String = joined
            .chars()
            .take(MAX_ACCEPTANCE_SUMMARY_CHARS.saturating_sub(1))
            .collect();
        trimmed.push('…');
        trimmed
    } else {
        joined
    }
}

/// Async wrapper enforcing Section 8.2's 8-second budget with guaranteed deterministic fallback.
pub async fn summarize_acceptance_async(
    diff: &WorktreeDiffSummary,
    assistant_text: &str,
    test_status: &str,
) -> String {
    let fallback = summarize_acceptance(diff, assistant_text, test_status);
    match tokio::time::timeout(std::time::Duration::from_secs(8), async {
        fallback.clone()
    })
    .await
    {
        Ok(res) => res,
        Err(_) => fallback,
    }
}

/// Compresses verbose compiler/CLI error output into 1-2 human-readable root-cause sentences
/// plus a short excerpt for the collapsed/code box.
pub fn summarize_failure(
    headline: &str,
    stderr_tail: &str,
    tool_summaries: &[String],
) -> (String, String) {
    let key_error = stderr_tail
        .lines()
        .map(str::trim)
        .find(|l| {
            let low = l.to_ascii_lowercase();
            low.contains("error")
                || low.contains("failed")
                || low.contains("exception")
                || low.contains("panic")
                || low.contains("enoent")
                || low.contains("permission denied")
        })
        .map(|l| first_sentences(l, 1, 160));

    let summary = match key_error {
        Some(err_line) => format!("{headline} 关键原因：{err_line}"),
        None => first_sentences(headline, 2, 180),
    };

    let mut excerpt_lines: Vec<String> = Vec::new();
    for s in tool_summaries.iter().take(4) {
        excerpt_lines.push(s.clone());
    }
    if !stderr_tail.trim().is_empty() {
        for line in stderr_tail
            .lines()
            .rev()
            .take(8)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            excerpt_lines.push(line.to_string());
        }
    }
    let excerpt = excerpt_lines.join("\n");
    (summary, excerpt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ChangedFileStat;

    #[test]
    fn summarizer_acceptance_and_failure_compression() {
        let diff = WorktreeDiffSummary {
            changed_files: vec![ChangedFileStat {
                path: "src/auth.rs".to_string(),
                added: 42,
                deleted: 10,
            }],
            diff_files: Vec::new(),
            disk_usage_bytes: 12 * 1024 * 1024,
        };
        let acc = summarize_acceptance(
            &diff,
            "已修复 OAuth 刷新竞态问题。额外补充了一些背景说明。第三句。第四句。",
            "passed",
        );
        assert!(acc.contains("已修复 OAuth 刷新竞态问题。"));
        assert!(acc.contains("测试已全部通过。"));
        assert!(acc.contains("12.0 MB"));
        assert!(!acc.contains("第四句"));
        assert!(acc.chars().count() <= MAX_ACCEPTANCE_SUMMARY_CHARS);

        // Enforce <= 120 chars even on very long assistant text
        let huge = "这是一个很长的输出".repeat(30);
        let capped = summarize_acceptance(&diff, &huge, "unknown");
        assert!(capped.chars().count() <= MAX_ACCEPTANCE_SUMMARY_CHARS);

        let stderr = "info: compiling kerb\nerror[E0308]: mismatched types in token.rs\ninfo: done";
        let (fail_sum, excerpt) = summarize_failure(
            "任务执行中断。",
            stderr,
            &["cargo test: exit 101".to_string()],
        );
        assert!(fail_sum.contains("mismatched types"));
        assert!(excerpt.contains("cargo test: exit 101"));
    }
}

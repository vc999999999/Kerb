//! Built-in Task Templates (`/bug`, `/feat`, `/refactor`, `/test`).
//! Follows `ade.md`: keep one unified worker, inject constraints and quota defaults via templates.

use crate::protocol::GlobalSettings;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTemplate {
    pub id: String,
    pub label: String,
    pub command: String,
    pub constraint: String,
    pub disk_limit_mb: i64,
    pub timeout_secs: i64,
    pub max_errors: i64,
}

pub fn builtin_templates() -> Vec<TaskTemplate> {
    vec![
        TaskTemplate {
            id: "bug".to_string(),
            label: "修 Bug".to_string(),
            command: "/bug".to_string(),
            constraint: "先复现根因再做最小化修复，必须补充回归单元测试并跑通验证。".to_string(),
            disk_limit_mb: 512,
            timeout_secs: 300,
            max_errors: 3,
        },
        TaskTemplate {
            id: "feat".to_string(),
            label: "写功能".to_string(),
            command: "/feat".to_string(),
            constraint: "遵循现有模块边界与代码风格，保持改动清晰内聚并完成自测。".to_string(),
            disk_limit_mb: 1024,
            timeout_secs: 600,
            max_errors: 3,
        },
        TaskTemplate {
            id: "refactor".to_string(),
            label: "重构".to_string(),
            command: "/refactor".to_string(),
            constraint: "保持外部行为完全等价，采用小步渐进式修改并在每轮完成验证。".to_string(),
            disk_limit_mb: 1024,
            timeout_secs: 600,
            max_errors: 3,
        },
        TaskTemplate {
            id: "test".to_string(),
            label: "补单测".to_string(),
            command: "/test".to_string(),
            constraint: "仅新增或修改测试文件，严禁修改业务逻辑源码。".to_string(),
            disk_limit_mb: 512,
            timeout_secs: 300,
            max_errors: 2,
        },
    ]
}

pub fn find_template(id: &str) -> Option<TaskTemplate> {
    let key = id.trim().trim_start_matches('/').to_ascii_lowercase();
    builtin_templates().into_iter().find(|t| t.id == key)
}

/// Parses an optional `/bug`, `/feat`, `/refactor`, or `/test` prefix from user input.
/// Returns `(Option<TaskTemplate>, cleaned_body)`.
pub fn parse_template_prefix(input: &str) -> (Option<TaskTemplate>, String) {
    let trimmed = input.trim();
    for tpl in builtin_templates() {
        let prefix_space = format!("{} ", tpl.command);
        let prefix_colon = format!("{}：", tpl.command);
        let prefix_ascii_colon = format!("{}:", tpl.command);
        if let Some(rest) = trimmed
            .strip_prefix(&prefix_space)
            .or_else(|| trimmed.strip_prefix(&prefix_colon))
            .or_else(|| trimmed.strip_prefix(&prefix_ascii_colon))
        {
            let body = rest.trim();
            if !body.is_empty() {
                return (Some(tpl), body.to_string());
            }
        }
    }
    (None, trimmed.to_string())
}

pub fn effective_limits(tpl: Option<&TaskTemplate>, settings: &GlobalSettings) -> (i64, i64, i64) {
    match tpl {
        Some(t) => (t.disk_limit_mb, t.timeout_secs, t.max_errors),
        None => (
            settings.default_disk_limit_mb.max(64),
            settings.default_timeout_secs.max(10),
            settings.default_max_errors.max(1),
        ),
    }
}

pub fn infer_template_from_text(text: &str) -> Option<TaskTemplate> {
    let lower = text.to_ascii_lowercase();
    if (lower.contains("单测") || lower.contains("测试") || lower.contains("test"))
        && !lower.contains("修复")
        && !lower.contains("bug")
    {
        return find_template("test");
    }
    if lower.contains("bug")
        || lower.contains("修")
        || lower.contains("报错")
        || lower.contains("竞态")
        || lower.contains("fix")
    {
        return find_template("bug");
    }
    if lower.contains("重构") || lower.contains("拆分") || lower.contains("refactor") {
        return find_template("refactor");
    }
    find_template("feat")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_prefix_parsing_and_quota_override() {
        let (tpl, body) = parse_template_prefix("/bug 修复登录态刷新竞态");
        let t = tpl.expect("expected bug template");
        assert_eq!(t.id, "bug");
        assert_eq!(body, "修复登录态刷新竞态");

        let settings = GlobalSettings::default();
        assert_eq!(effective_limits(Some(&t), &settings), (512, 300, 3));

        let (tpl_test, body_test) = parse_template_prefix("/test 补齐限流中间件测试");
        assert_eq!(tpl_test.as_ref().unwrap().id, "test");
        assert_eq!(body_test, "补齐限流中间件测试");
        assert_eq!(
            effective_limits(tpl_test.as_ref(), &settings),
            (512, 300, 2)
        );

        let (none_tpl, plain) = parse_template_prefix("普通任务描述");
        assert!(none_tpl.is_none());
        assert_eq!(plain, "普通任务描述");
        assert_eq!(effective_limits(None, &settings), (1024, 600, 3));
    }
}

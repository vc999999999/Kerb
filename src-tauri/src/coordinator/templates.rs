//! Built-in Task Templates (`/bug`, `/feat`, `/refactor`, `/test`).
//! Follows `docs/PRD.md`: keep one unified worker, inject constraints and quota defaults via templates.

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
            id: "brief".to_string(),
            label: "急报分批".to_string(),
            command: "/brief".to_string(),
            constraint: "【急报三段出数协议】严禁一开始跑全量 SQL！必须分批汇报，每完成一批立即单独发一条消息：\n1) 第 1 批（≤30s）：先看表结构/分区与 LIMIT 100 抽样，立刻回报口径确认与估算量级；\n2) 第 2 批：只算最核心的 1～3 个汇总指标（先按分区/时间过滤输入。聚合后的 LIMIT 不限制扫描量），立刻输出可直接贴进汇报的精简结论；\n3) 第 3 批：如需全量明细或无界扫描，必须先停下请示用户确认。".to_string(),
            disk_limit_mb: 512,
            timeout_secs: 90,
            max_errors: 3,
        },
        TaskTemplate {
            id: "data".to_string(),
            label: "查数据".to_string(),
            command: "/data".to_string(),
            constraint: "【SQL 防全量规范】聚合、排序和多表查询先限定输入分区，不能依赖结果 LIMIT 控制扫描量。简单抽样 LIMIT ≤ 200。先查表结构/EXPLAIN/行数与分区范围，每得到一批阶段性结果立即单独发一条消息汇报。".to_string(),
            disk_limit_mb: 512,
            timeout_secs: 180,
            max_errors: 3,
        },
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
        let cmd_len = tpl.command.len();
        if trimmed.len() >= cmd_len
            && trimmed
                .get(..cmd_len)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&tpl.command))
        {
            if let Some(rest) = trimmed[cmd_len..]
                .strip_prefix(|c: char| c.is_whitespace() || matches!(c, ':' | '：'))
            {
                let body = rest.trim();
                if !body.is_empty() {
                    return (Some(tpl), body.to_string());
                }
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
    if lower.contains("急报")
        || lower.contains("汇报")
        || lower.contains("快数")
        || lower.contains("分批")
    {
        return find_template("brief");
    }
    if lower.contains("sql")
        || lower.contains("查数")
        || lower.contains("查询")
        || lower.contains("统计")
        || lower.contains("口径")
        || lower.contains("报表")
    {
        return find_template("data");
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

        let (tpl_brief, body_brief) = parse_template_prefix("/brief 统计昨日核心转化并汇报");
        assert_eq!(tpl_brief.as_ref().unwrap().id, "brief");
        assert_eq!(body_brief, "统计昨日核心转化并汇报");
        assert_eq!(
            effective_limits(tpl_brief.as_ref(), &settings),
            (512, 90, 3)
        );

        let (tpl_data, body_data) = parse_template_prefix("/data 查询近7天订单汇总");
        assert_eq!(tpl_data.as_ref().unwrap().id, "data");
        assert_eq!(body_data, "查询近7天订单汇总");
        assert_eq!(
            effective_limits(tpl_data.as_ref(), &settings),
            (512, 180, 3)
        );
    }
}

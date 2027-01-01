//! Lightweight Lead Brain connected directly to the user's local Magpie gateway
//! (`~/.kerb/magpie.json`). Separates thinking from execution:
//! - Triage natural-language input: reply directly vs dispatch full-Brief squad workers vs plan vs follow-up
//! - Review worker outputs against acceptance evidence before handing off to the user
//! - Strictly loopback-only with zero extra HTTP dependencies and instant deterministic fallback

use crate::protocol::{EventKind, Project, Task};
use crate::store::EventStore;
use crate::worktree::WorktreeDiffSummary;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const TRIAGE_TIMEOUT_SECS: u64 = 30;
const REVIEW_TIMEOUT_SECS: u64 = 8;

#[derive(Debug, Clone, Deserialize)]
pub struct MagpieConfig {
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    #[serde(rename = "apiKey", default)]
    pub api_key: String,
    pub model: String,
    #[serde(default)]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadTaskSpec {
    pub title: String,
    #[serde(default)]
    pub template: Option<String>,
    pub brief: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeadDecision {
    Reply {
        text: String,
    },
    Dispatch {
        reply: String,
        tasks: Vec<LeadTaskSpec>,
    },
    Plan {
        reply: String,
        tasks: Vec<LeadTaskSpec>,
        conflict_notes: Vec<String>,
    },
    FollowUp {
        task_id: String,
        reply: String,
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerReview {
    pub summary: String,
    pub verdict: String, // "pass" | "needs_more_evidence"
    #[serde(default)]
    pub rework_note: Option<String>,
}

impl MagpieConfig {
    pub fn config_path() -> PathBuf {
        if let Ok(custom) = std::env::var("KERB_MAGPIE_CONFIG") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        crate::worktree::expand_tilde("~/.kerb/magpie.json")
    }

    /// Loads and validates `~/.kerb/magpie.json`. Returns `None` when disabled, missing,
    /// incomplete, or pointing outside localhost/127.0.0.1.
    pub fn load() -> Option<Self> {
        if std::env::var("KERB_DISABLE_BRAIN")
            .ok()
            .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
        {
            return None;
        }
        let has_explicit = std::env::var("KERB_MAGPIE_CONFIG")
            .ok()
            .is_some_and(|v| !v.trim().is_empty());
        if cfg!(test) && !has_explicit {
            return None;
        }
        let raw = std::fs::read_to_string(Self::config_path()).ok()?;
        Self::parse_and_validate(&raw)
    }

    pub(crate) fn parse_and_validate(raw: &str) -> Option<Self> {
        let cfg: Self = serde_json::from_str(raw).ok()?;
        if cfg.model.trim().is_empty() {
            return None;
        }
        parse_loopback_url(&cfg.base_url)?;
        Some(cfg)
    }
}

/// Parses strictly loopback `http://127.0.0.1[:port][/base]` or `http://localhost[:port][/base]`.
fn parse_loopback_url(base_url: &str) -> Option<(String, u16, String)> {
    let rest = base_url
        .trim()
        .trim_end_matches('/')
        .strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.contains('@') || authority.contains(['?', '#', '\\']) {
        return None;
    }
    let (host, port_str) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if !matches!(host, "127.0.0.1" | "localhost") {
        return None;
    }
    let port: u16 = match port_str {
        Some(p) => p.parse().ok()?,
        None => 80,
    };
    Some((host.to_string(), port, path.to_string()))
}

fn decode_chunked(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < body.len() {
        let line_end = body[pos..].windows(2).position(|w| w == b"\r\n")?;
        let size_line = std::str::from_utf8(&body[pos..pos + line_end]).ok()?.trim();
        let size_hex = size_line.split(';').next()?.trim();
        let chunk_len = usize::from_str_radix(size_hex, 16).ok()?;
        pos += line_end + 2;
        if chunk_len == 0 {
            return Some(out);
        }
        if pos + chunk_len > body.len() {
            return None;
        }
        out.extend_from_slice(&body[pos..pos + chunk_len]);
        pos += chunk_len;
        if pos + 2 <= body.len() && &body[pos..pos + 2] == b"\r\n" {
            pos += 2;
        }
    }
    Some(out)
}

fn parse_http_response(raw: &[u8]) -> Option<(u16, Vec<u8>)> {
    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let header_text = std::str::from_utf8(&raw[..sep]).ok()?;
    let mut lines = header_text.lines();
    let status_line = lines.next()?;
    let status_code: u16 = status_line.split_whitespace().nth(1)?.parse().ok()?;
    let mut is_chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "transfer-encoding" && val.to_ascii_lowercase().contains("chunked") {
                is_chunked = true;
            } else if key == "content-length" {
                content_length = val.parse().ok();
            }
        }
    }
    let raw_body = &raw[sep + 4..];
    let body = if is_chunked {
        decode_chunked(raw_body)?
    } else if let Some(len) = content_length {
        raw_body.get(..len).unwrap_or(raw_body).to_vec()
    } else {
        raw_body.to_vec()
    };
    Some((status_code, body))
}

async fn post_chat_completion(
    cfg: &MagpieConfig,
    session_id: &str,
    system_prompt: &str,
    user_prompt: &str,
    timeout_secs: u64,
) -> Option<String> {
    let (host, port, base_path) = parse_loopback_url(&cfg.base_url)?;
    let endpoint = format!("{base_path}/chat/completions");
    let mut payload = json!({
        "model": cfg.model.trim(),
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ],
        "temperature": 0.2,
        "stream": false
    });
    if let Some(effort) = cfg
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        payload["reasoning_effort"] = json!(effort);
    }
    let body_bytes = serde_json::to_vec(&payload).ok()?;
    let key = if cfg.api_key.trim().is_empty() {
        "magpie-kerb"
    } else {
        cfg.api_key.trim()
    };
    let req = format!(
        "POST {endpoint} HTTP/1.1\r\n\
         Host: {host}:{port}\r\n\
         Authorization: Bearer {key}\r\n\
         Content-Type: application/json\r\n\
         Accept: application/json\r\n\
         User-Agent: kerb/{}\r\n\
         X-Magpie-Session: {session_id}\r\n\
         Connection: close\r\n\
         Content-Length: {}\r\n\r\n",
        env!("CARGO_PKG_VERSION"),
        body_bytes.len()
    );

    let mut full_req = Vec::with_capacity(req.len() + body_bytes.len());
    full_req.extend_from_slice(req.as_bytes());
    full_req.extend_from_slice(&body_bytes);
    let timeout = Duration::from_secs(timeout_secs);
    tokio::task::spawn_blocking(move || {
        let addr = (host.as_str(), port).to_socket_addrs().ok()?.next()?;
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).ok()?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        stream.write_all(&full_req).ok()?;
        stream.flush().ok()?;

        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 4096];
        // The per-read timeout bounds one read, not the response. A server that trickles
        // bytes or never closes the connection must not extend the whole request forever.
        let started = std::time::Instant::now();
        loop {
            if started.elapsed() > timeout {
                return None;
            }
            let n = stream.read(&mut chunk).ok()?;
            if n == 0 {
                break;
            }
            if buf.len() + n > MAX_RESPONSE_BYTES {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        let (status, body) = parse_http_response(&buf)?;
        if !(200..300).contains(&status) {
            return None;
        }
        let json: Value = serde_json::from_slice(&body).ok()?;
        let content = json
            .get("choices")?
            .get(0)?
            .get("message")?
            .get("content")?;
        if let Some(s) = content.as_str() {
            return Some(s.to_string());
        }
        if let Some(arr) = content.as_array() {
            let joined = arr
                .iter()
                .filter_map(|part| part.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("");
            if !joined.is_empty() {
                return Some(joined);
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

pub(super) fn extract_json_object(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if v.is_object() {
            return Some(v);
        }
    }
    let stripped = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .and_then(|s| s.strip_suffix("```"))
        .map(str::trim)
        .unwrap_or(trimmed);
    if let Ok(v) = serde_json::from_str::<Value>(stripped) {
        if v.is_object() {
            return Some(v);
        }
    }
    let start = stripped.find('{')?;
    let end = stripped.rfind('}')?;
    let v: Value = serde_json::from_str(stripped.get(start..=end)?).ok()?;
    v.is_object().then_some(v)
}

fn normalize_template(raw: Option<&str>) -> Option<String> {
    match raw?
        .trim()
        .trim_start_matches('/')
        .to_ascii_lowercase()
        .as_str()
    {
        "brief" | "data" | "bug" | "feat" | "refactor" | "test" => {
            Some(raw?.trim().trim_start_matches('/').to_ascii_lowercase())
        }
        _ => None,
    }
}

fn parse_task_specs(arr: Option<&Vec<Value>>) -> Vec<LeadTaskSpec> {
    let Some(arr) = arr else {
        return Vec::new();
    };
    arr.iter()
        .take(4)
        .filter_map(|item| {
            let title = item.get("title")?.as_str()?.trim();
            let brief = item
                .get("brief")
                .or_else(|| item.get("prompt"))
                .and_then(Value::as_str)
                .unwrap_or(title)
                .trim();
            if title.is_empty() || brief.is_empty() {
                return None;
            }
            Some(LeadTaskSpec {
                title: title.chars().take(28).collect(),
                template: normalize_template(item.get("template").and_then(Value::as_str)),
                brief: brief.to_string(),
            })
        })
        .collect()
}

fn parse_lead_decision(raw: &str) -> Option<LeadDecision> {
    let val = extract_json_object(raw)?;
    let action = val
        .get("action")
        .and_then(Value::as_str)?
        .trim()
        .to_ascii_lowercase();
    let reply = val
        .get("reply")
        .or_else(|| val.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    match action.as_str() {
        "reply" => (!reply.is_empty()).then_some(LeadDecision::Reply { text: reply }),
        "dispatch" => {
            let tasks = parse_task_specs(val.get("tasks").and_then(Value::as_array));
            if tasks.is_empty() {
                return (!reply.is_empty()).then_some(LeadDecision::Reply { text: reply });
            }
            let r = if reply.is_empty() {
                format!("已派发 {} 个任务。", tasks.len())
            } else {
                reply
            };
            Some(LeadDecision::Dispatch { reply: r, tasks })
        }
        "plan" => {
            let tasks = parse_task_specs(val.get("tasks").and_then(Value::as_array));
            if tasks.is_empty() {
                return (!reply.is_empty()).then_some(LeadDecision::Reply { text: reply });
            }
            let conflict_notes = val
                .get("conflict_notes")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            Some(LeadDecision::Plan {
                reply,
                tasks,
                conflict_notes,
            })
        }
        "follow_up" | "followup" => {
            let task_id = val.get("task_id")?.as_str()?.trim().to_string();
            let message = val.get("message")?.as_str()?.trim().to_string();
            if task_id.is_empty() || message.is_empty() {
                return None;
            }
            let r = if reply.is_empty() {
                "已将该补充要求转发给对应任务继续处理。".to_string()
            } else {
                reply
            };
            Some(LeadDecision::FollowUp {
                task_id,
                reply: r,
                message,
            })
        }
        _ => None,
    }
}

fn build_lead_context(store: &EventStore, project: &Project, user_message: &str) -> String {
    let memories = store.recall_memories_for_prompt(&project.id, user_message, 6);
    let mem_block = if memories.is_empty() {
        "（无相关个人记忆）".to_string()
    } else {
        memories
            .iter()
            .map(|m| format!("- [{}] {}", m.category, m.content.trim()))
            .collect::<Vec<_>>()
            .join("\n")
    };

    let tasks = store.list_tasks_by_project(&project.id).unwrap_or_default();
    let active_tasks: Vec<_> = tasks
        .iter()
        .filter(|t| !t.state.is_hidden_archive())
        .take(12)
        .map(|t| {
            let err = t
                .last_error_summary
                .as_deref()
                .map(|s| format!(" · 错误: {s}"))
                .unwrap_or_default();
            format!(
                "- id={} | title={} | state={} | stage={}{}",
                t.id,
                t.title,
                t.state.as_str(),
                t.stage,
                err
            )
        })
        .collect();
    let task_block = if active_tasks.is_empty() {
        "（当前没有活跃任务）".to_string()
    } else {
        active_tasks.join("\n")
    };

    let recent_chat: Vec<String> = store
        .get_bootstrap_state()
        .ok()
        .map(|boot| {
            boot.coordinator_events
                .into_iter()
                .filter(|e| e.project_id == project.id && e.kind == EventKind::Message)
                .rev()
                .take(6)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .filter_map(|e| {
                    let role = e
                        .payload
                        .get("role")
                        .and_then(Value::as_str)
                        .unwrap_or("bot");
                    let text = e
                        .payload
                        .get("text")
                        .or_else(|| e.payload.get("summary"))
                        .and_then(Value::as_str)?;
                    let short: String = text.chars().take(240).collect();
                    Some(format!("{role}: {short}"))
                })
                .collect()
        })
        .unwrap_or_default();
    let chat_block = if recent_chat.is_empty() {
        "（新对话）".to_string()
    } else {
        recent_chat.join("\n")
    };

    format!(
        "当前工作区：{}（路径：{}）\n\
         项目自定义约束：{}\n\n\
         [个人记忆]\n{mem_block}\n\n\
         [当前小队任务]\n{task_block}\n\n\
         [最近主控对话]\n{chat_block}\n\n\
         [用户最新输入]\n{}",
        project.name,
        project.repo_path,
        project.coordinator_instructions.trim(),
        user_message.trim()
    )
}

const LEAD_SYSTEM_PROMPT: &str = "\
你是 Kerb 的轻量主脑（Lead），负责理解意图、安排小队和向用户汇报。你绝不亲自读写文件、查数据库或执行命令，实际执行都交给后台 Codex 队员。\n\
严格输出一个 JSON 对象，不要输出任何额外文字或解释。\n\
可选 action：\n\
1. {\"action\":\"reply\",\"reply\":\"简洁人话回复\"}\n\
   适用：用户问口径/查已记住的表知识/问进度/闲聊/需求太模糊需要确认关键边界。\n\
2. {\"action\":\"dispatch\",\"reply\":\"1句说明派发了什么\",\"tasks\":[{\"title\":\"<=18字标题\",\"template\":\"brief|data|bug|feat|refactor|test\",\"brief\":\"完整自包含简报\"}]}\n\
   适用：用户明确要查数、急报、改代码、写脚本或并行做 1~4 件独立且边界清楚的事。注意：队员看不到你和用户的对话，每个 brief 必须完整写明目标、相关表结构/分区/口径约束、防全量或分批要求（数据类优先）、以及怎样才算完成（需要给出哪些验证证据）。\n\
3. {\"action\":\"plan\",\"reply\":\"1句说明为何先确认\",\"tasks\":[...],\"conflict_notes\":[\"可选注意点\"]}\n\
   适用：需求庞大、多模块有重叠风险，或需要先让用户确认拆解方案再并发启动。\n\
4. {\"action\":\"follow_up\",\"task_id\":\"现有任务id\",\"reply\":\"1句说明已转发\",\"message\":\"补充指令\"}\n\
   适用：用户明确在追问/补充/打回某个已完成、待确认或失败的现有任务（必须使用列表中真实存在的 id，且不要打扰 running 中的任务）。\n\
纪律：reply 用自然简洁中文（≤3 句）；数据汇报类任务优先用 template=\"brief\" 或 \"data\"。";

/// Runs the Lead Brain via Magpie's local gateway. Returns `None` when disconnected,
/// unreachable, timed out, or emitting invalid JSON so callers fall back cleanly.
pub async fn lead_decide(
    store: &EventStore,
    project: &Project,
    user_message: &str,
) -> Option<LeadDecision> {
    let cfg = MagpieConfig::load()?;
    let user_prompt = build_lead_context(store, project, user_message);
    let session = format!("kerb-lead-{}", project.id);
    let raw = post_chat_completion(
        &cfg,
        &session,
        LEAD_SYSTEM_PROMPT,
        &user_prompt,
        TRIAGE_TIMEOUT_SECS,
    )
    .await?;
    parse_lead_decision(&raw)
}

const REVIEW_SYSTEM_PROMPT: &str = "\
你是 Kerb 的主脑验收官。你只根据队员提交的最终回复和改动统计，完成两件事并严格输出 JSON：\n\
{\"summary\":\"3句以内、不超过120字的中文人话总结\",\"verdict\":\"pass 或 needs_more_evidence\",\"rework_note\":\"若 needs_more_evidence 则给出简洁具体的补证要求，否则空字符串\"}\n\
判据：若任务明显是查数/改代码/修复，而回复过于空洞（只说“已完成/已处理”却没有任何数字、口径、样本、文件改动或验证结果），标为 needs_more_evidence；否则标为 pass。不要吹毛求疵。";

/// Compresses worker output and checks acceptance evidence via Magpie's Lead Brain.
/// Always falls back cleanly to `fallback_summary` with `verdict: "pass"`.
pub async fn verify_worker_output(
    task: &Task,
    assistant_text: &str,
    diff: &WorktreeDiffSummary,
    fallback_summary: &str,
) -> WorkerReview {
    let fallback = WorkerReview {
        summary: fallback_summary.to_string(),
        verdict: "pass".to_string(),
        rework_note: None,
    };
    let Some(cfg) = MagpieConfig::load() else {
        return fallback;
    };
    let files_summary = if diff.changed_files.is_empty() {
        "无文件改动".to_string()
    } else {
        diff.changed_files
            .iter()
            .take(8)
            .map(|f| format!("{} (+{}/-{})", f.path, f.added, f.deleted))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let excerpt: String = assistant_text.trim().chars().take(1800).collect();
    let user_prompt = format!(
        "任务标题：{}\n任务模板：{}\n改动文件：{files_summary}\n队员回复：\n{excerpt}",
        task.title,
        task.task_template.as_deref().unwrap_or("无")
    );
    let session = format!("kerb-review-{}", task.id);
    let Some(raw) = post_chat_completion(
        &cfg,
        &session,
        REVIEW_SYSTEM_PROMPT,
        &user_prompt,
        REVIEW_TIMEOUT_SECS,
    )
    .await
    else {
        return fallback;
    };
    let Some(val) = extract_json_object(&raw) else {
        return fallback;
    };
    let summary = val
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect())
        .unwrap_or_else(|| fallback_summary.to_string());
    let verdict = match val.get("verdict").and_then(Value::as_str).unwrap_or("pass") {
        "needs_more_evidence" => "needs_more_evidence",
        _ => "pass",
    };
    let rework_note = (verdict == "needs_more_evidence")
        .then(|| {
            val.get("rework_note")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        })
        .flatten();
    WorkerReview {
        summary,
        verdict: verdict.to_string(),
        rework_note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn validates_loopback_urls_and_parses_lead_decisions() {
        assert!(MagpieConfig::parse_and_validate(
            r#"{"baseUrl":"http://127.0.0.1:3425/v1","apiKey":"magpie-kerb","model":"qwen/max"}"#
        )
        .is_some());
        assert!(MagpieConfig::parse_and_validate(
            r#"{"baseUrl":"http://localhost:3425/v1","model":"qwen/max"}"#
        )
        .is_some());
        // Reject non-loopback or missing model
        assert!(MagpieConfig::parse_and_validate(
            r#"{"baseUrl":"https://evil.example/v1","model":"qwen/max"}"#
        )
        .is_none());
        assert!(MagpieConfig::parse_and_validate(
            r#"{"baseUrl":"http://127.0.0.1:3425/v1","model":""}"#
        )
        .is_none());

        let d = parse_lead_decision(
            "```json\n{\"action\":\"dispatch\",\"reply\":\"已派发查数\",\"tasks\":[{\"title\":\"昨日订单\",\"template\":\"brief\",\"brief\":\"先查 dt 最新分区，LIMIT 100 抽样后汇报核心指标。\"}]}\n```",
        )
        .unwrap();
        match d {
            LeadDecision::Dispatch { reply, tasks } => {
                assert_eq!(reply, "已派发查数");
                assert_eq!(tasks.len(), 1);
                assert_eq!(tasks[0].template.as_deref(), Some("brief"));
                assert!(tasks[0].brief.contains("LIMIT 100"));
            }
            _ => panic!("expected Dispatch"),
        }

        let r =
            parse_lead_decision(r#"{"action":"reply","reply":"dwd_orders 按 dt 分区。"}"#).unwrap();
        assert!(matches!(r, LeadDecision::Reply { .. }));
    }

    #[test]
    fn decodes_chunked_http_response() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let (status, body) = parse_http_response(raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"hello world");
    }

    #[tokio::test]
    async fn loopback_mock_magpie_supports_triage_and_review() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            for idx in 0..2 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut req = vec![0u8; 8192];
                let _ = sock.read(&mut req).unwrap();
                let body_str = if idx == 0 {
                    json!({
                        "choices": [{
                            "message": {
                                "content": r#"{"action":"reply","reply":"昨日 GMV 口径剔除测试账号与全额退款。"}"#
                            }
                        }]
                    })
                    .to_string()
                } else {
                    json!({
                        "choices": [{
                            "message": {
                                "content": r#"{"summary":"队员仅回复已完成，未附数据样本。","verdict":"needs_more_evidence","rework_note":"请补充具体行数、日期分区和样本结果。"}"#
                            }
                        }]
                    })
                    .to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body_str}",
                    body_str.len()
                );
                let _ = sock.write_all(resp.as_bytes());
                let _ = sock.flush();
                let _ = sock.shutdown(std::net::Shutdown::Both);
            }
        });

        let cfg = MagpieConfig {
            base_url: format!("http://{addr}/v1"),
            api_key: "magpie-kerb".into(),
            model: "test-brain".into(),
            effort: Some("low".into()),
        };
        let reply_raw = post_chat_completion(&cfg, "s1", "sys", "口径", 5)
            .await
            .unwrap();
        match parse_lead_decision(&reply_raw).unwrap() {
            LeadDecision::Reply { text } => assert!(text.contains("GMV")),
            _ => panic!("expected Reply"),
        }

        let review_raw = post_chat_completion(&cfg, "s2", "sys", "已完成", 5)
            .await
            .unwrap();
        let val = extract_json_object(&review_raw).unwrap();
        assert_eq!(val["verdict"], "needs_more_evidence");
        srv.join().unwrap();
    }
}

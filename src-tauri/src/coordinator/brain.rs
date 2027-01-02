//! Optional loopback-only Magpie summarizer. No dispatch or review authority.
use crate::protocol::Task;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::time::Duration;

const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const SUMMARY_TIMEOUT_SECS: u64 = 8;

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

pub async fn summarize_output(task: &Task, assistant_text: &str, fallback_summary: &str) -> String {
    let fallback = fallback_summary.to_owned();
    let Some(cfg) = MagpieConfig::load() else {
        return fallback;
    };
    let excerpt: String = assistant_text.chars().take(1800).collect();
    let user_prompt = format!("任务：{}\n队员回复：{excerpt}", task.title);
    let session = format!("kerb-summary-{}", task.id);
    let Some(raw) = post_chat_completion(
        &cfg,
        &session,
        "仅压缩队员回复，不评价、不判断是否通过。用三句以内、不超过120字的中文人话，输出 JSON 对象，唯一字段 summary。",
        &user_prompt,
        SUMMARY_TIMEOUT_SECS,
    )
    .await
    else {
        return fallback;
    };
    let Some(val) = extract_json_object(&raw) else {
        return fallback;
    };
    val.get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| super::summarizer::first_sentences(s, 3, 119))
        .unwrap_or(fallback)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn validates_loopback_urls() {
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
    }

    #[test]
    fn decodes_chunked_http_response() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let (status, body) = parse_http_response(raw).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"hello world");
    }

    #[tokio::test]
    async fn loopback_mock_magpie_supports_summary() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut req = vec![0u8; 8192];
            let _ = sock.read(&mut req).unwrap();
            let body_str = json!({
                "choices": [{
                    "message": {
                        "content": r#"{"summary":"已修复重试问题。"}"#
                    }
                }]
            })
            .to_string();
            let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body_str}",
                    body_str.len()
                );
            let _ = sock.write_all(resp.as_bytes());
            let _ = sock.flush();
            let _ = sock.shutdown(std::net::Shutdown::Both);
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
        let val = extract_json_object(&reply_raw).unwrap();
        assert_eq!(val["summary"], "已修复重试问题。");
        srv.join().unwrap();
    }
}

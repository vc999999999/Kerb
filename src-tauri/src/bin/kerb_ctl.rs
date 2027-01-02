//! Minimal zero-dependency CLI for driving Kerb's Lead Control Bridge (`~/.kerb/control.sock`).

use serde_json::{json, Value};
use std::env;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

fn sock_path() -> PathBuf {
    if let Ok(custom) = env::var("KERB_CONTROL_SOCK") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".kerb").join("control.sock")
}

fn flag_value(args: &[String], name: &str) -> Option<String> {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == name {
            return Some(args[i + 1].clone());
        }
        i += 1;
    }
    None
}

fn usage() -> &'static str {
    "Usage:
  kerb-ctl status [--project <id>]
  kerb-ctl plan <lead_id> '<JSON array of {title,prompt,scope_hint}>'
  kerb-ctl spawn --parent <lead_id> --role engineer|reviewer --title <approved title> [--adapter <a>] [--base-ref <branch|oid>]
  kerb-ctl stop_squad <lead_id>
  kerb-ctl wait <task_id>... [--timeout <secs>]
  kerb-ctl steer <task_id> <message>
  kerb-ctl diff <task_id>
  kerb-ctl dna [--project <id>]
  kerb-ctl propose --project <id> --kind <kind> --pattern <pat> [--value <val>] --title <t> --rationale <r>"
}

#[cfg(unix)]
fn send_request(payload: Value) -> Result<Value, String> {
    let path = sock_path();
    let mut stream = std::os::unix::net::UnixStream::connect(&path)
        .map_err(|e| format!("无法连接 Kerb 控制套接字 {}: {e}", path.display()))?;
    let line = format!(
        "{}\n",
        serde_json::to_string(&payload).map_err(|e| e.to_string())?
    );
    stream
        .write_all(line.as_bytes())
        .map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader.read_line(&mut resp).map_err(|e| e.to_string())?;
    serde_json::from_str(resp.trim()).map_err(|e| format!("响应解析失败: {e}"))
}

#[cfg(not(unix))]
fn send_request(_payload: Value) -> Result<Value, String> {
    Err("kerb-ctl 仅支持 Unix 系统".to_string())
}

fn build_payload(args: &[String]) -> Result<Value, String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err(usage().to_string());
    };
    let rest = &args[1..];
    match cmd {
        "status" => Ok(json!({
            "cmd": "status",
            "project_id": flag_value(rest, "--project"),
        })),
        "plan" => {
            let [parent, items] = rest else {
                return Err(usage().into());
            };
            let items: Vec<Value> = serde_json::from_str(items).map_err(|e| e.to_string())?;
            Ok(json!({"cmd":"plan","parent_task_id":parent,"items":items}))
        }
        "stop_squad" => {
            Ok(json!({"cmd":"stop_squad","parent_task_id":rest.first().ok_or("缺少 lead_id")?}))
        }
        "spawn" => {
            let title = flag_value(rest, "--title").ok_or("缺少 --title")?;
            Ok(json!({
                "cmd": "spawn",
                "project_id": flag_value(rest, "--project"),
                "title": title,
                "parent_task_id":flag_value(rest,"--parent").ok_or("缺少 --parent")?,
                "squad_role":flag_value(rest,"--role").ok_or("缺少 --role")?,
                "base_ref":flag_value(rest,"--base-ref"),
                "adapter": flag_value(rest, "--adapter"),
            }))
        }
        "wait" => {
            let timeout = flag_value(rest, "--timeout").and_then(|s| s.parse::<u64>().ok());
            let mut task_ids = Vec::new();
            let mut i = 0;
            while i < rest.len() {
                if rest[i] == "--timeout" {
                    i += 2;
                    continue;
                }
                if !rest[i].starts_with("--") {
                    task_ids.push(rest[i].clone());
                }
                i += 1;
            }
            if task_ids.is_empty() {
                return Err("wait 至少需要一个 task_id".to_string());
            }
            Ok(json!({
                "cmd": "wait",
                "task_ids": task_ids,
                "timeout_secs": timeout,
            }))
        }
        "steer" => {
            if rest.len() < 2 {
                return Err("用法: kerb-ctl steer <task_id> <message>".to_string());
            }
            Ok(json!({
                "cmd": "steer",
                "task_id": rest[0],
                "message": rest[1..].join(" "),
            }))
        }
        "diff" => {
            let Some(tid) = rest.first() else {
                return Err("用法: kerb-ctl diff <task_id>".to_string());
            };
            Ok(json!({
                "cmd": "diff",
                "task_id": tid,
            }))
        }
        "dna" => Ok(json!({
            "cmd": "dna",
            "project_id": flag_value(rest, "--project"),
        })),
        "propose" => {
            let project_id = flag_value(rest, "--project").ok_or("缺少 --project")?;
            let kind = flag_value(rest, "--kind").ok_or("缺少 --kind")?;
            let pattern = flag_value(rest, "--pattern").ok_or("缺少 --pattern")?;
            let title = flag_value(rest, "--title").ok_or("缺少 --title")?;
            let rationale = flag_value(rest, "--rationale").ok_or("缺少 --rationale")?;
            Ok(json!({
                "cmd": "propose",
                "project_id": project_id,
                "kind": kind,
                "pattern": pattern,
                "value": flag_value(rest, "--value").unwrap_or_default(),
                "title": title,
                "rationale": rationale,
            }))
        }
        "-h" | "--help" | "help" => Err(usage().to_string()),
        other => Err(format!("未知子命令: {other}\n\n{}", usage())),
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let payload = match build_payload(&args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(1);
        }
    };
    match send_request(payload) {
        Ok(resp) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&resp).unwrap_or_else(|_| resp.to_string())
            );
            if resp.get("ok").and_then(|v| v.as_bool()) != Some(true) {
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}

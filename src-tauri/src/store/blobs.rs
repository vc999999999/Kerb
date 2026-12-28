//! External blob storage for oversized event payloads (> 64 KB).
//! Keeps SQLite fast to boot while preserving full command logs on disk under `~/.kerb/blobs/`.

use crate::worktree::expand_tilde;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const MAX_INLINE_PAYLOAD_BYTES: usize = 64 * 1024;
const PREVIEW_CHARS: usize = 2000;

#[derive(Debug, Clone)]
pub struct BlobSpillMeta {
    pub blob_path: String,
    pub byte_size: usize,
    pub preview: String,
}

pub fn default_blobs_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("KERB_BLOBS_DIR") {
        let p = expand_tilde(&custom);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    expand_tilde("~/.kerb/blobs")
}

/// If the serialized payload exceeds `MAX_INLINE_PAYLOAD_BYTES`, writes the full JSON
/// payload to `<blobs_dir>/<event_id>.log` and returns a compact preview payload with `raw_ref`
/// plus `BlobSpillMeta` so callers can emit a companion `blob_offloaded` event.
pub fn maybe_spill_payload_with_meta(
    event_id: &str,
    payload: &Value,
    blobs_dir: &Path,
) -> (Value, Option<BlobSpillMeta>) {
    let Ok(raw_json) = serde_json::to_string(payload) else {
        return (payload.clone(), None);
    };
    if raw_json.len() <= MAX_INLINE_PAYLOAD_BYTES {
        return (payload.clone(), None);
    }

    if std::fs::create_dir_all(blobs_dir).is_err() {
        return (payload.clone(), None);
    }
    let file_name = format!("{event_id}.log");
    let full_path = blobs_dir.join(&file_name);
    if std::fs::write(&full_path, &raw_json).is_err() {
        return (payload.clone(), None);
    }

    let raw_bytes = raw_json.len();
    let preview: String = raw_json.chars().take(PREVIEW_CHARS).collect();
    let short_preview: String = raw_json.chars().take(240).collect();
    let meta = BlobSpillMeta {
        blob_path: file_name.clone(),
        byte_size: raw_bytes,
        preview: format!("{short_preview}…"),
    };

    let mut spilled = payload.clone();
    let out = if let Some(obj) = spilled.as_object_mut() {
        // Trim known heavy fields while retaining high-signal metadata
        if let Some(items) = obj.get("items").and_then(Value::as_array) {
            if items.len() > 20 {
                let head: Vec<Value> = items.iter().take(20).cloned().collect();
                obj.insert("items".to_string(), Value::Array(head));
            }
        }
        if let Some(ctx) = obj.get("context_preview").and_then(Value::as_str) {
            if ctx.chars().count() > PREVIEW_CHARS {
                let short: String = ctx.chars().take(PREVIEW_CHARS).collect();
                obj.insert("context_preview".to_string(), json!(format!("{short}…")));
            }
        }
        if let Some(summary) = obj.get("summary").and_then(Value::as_str) {
            if summary.chars().count() > PREVIEW_CHARS {
                let short: String = summary.chars().take(PREVIEW_CHARS).collect();
                obj.insert("summary".to_string(), json!(format!("{short}…")));
            }
        }
        if let Some(diffs) = obj.get("diff_files").and_then(Value::as_array) {
            let trimmed_diffs: Vec<Value> = diffs
                .iter()
                .map(|d| {
                    let mut copy = d.clone();
                    if let Some(m) = copy.as_object_mut() {
                        if let Some(lines) = m.get("lines").and_then(Value::as_array) {
                            if lines.len() > 120 {
                                let head: Vec<Value> = lines.iter().take(120).cloned().collect();
                                m.insert("lines".to_string(), Value::Array(head));
                                m.insert("truncated".to_string(), json!(true));
                            }
                        }
                    }
                    copy
                })
                .collect();
            obj.insert("diff_files".to_string(), Value::Array(trimmed_diffs));
        }
        obj.insert("raw_ref".to_string(), json!(file_name));
        obj.insert("raw_bytes".to_string(), json!(raw_bytes));
        obj.insert("spilled_to_blob".to_string(), json!(true));
        if obj.get("summary").is_none() && obj.get("context_preview").is_none() {
            obj.insert("context_preview".to_string(), json!(format!("{preview}…")));
        }
        spilled
    } else {
        json!({
            "context_preview": format!("{preview}…"),
            "raw_ref": file_name,
            "raw_bytes": raw_bytes,
            "spilled_to_blob": true
        })
    };
    (out, Some(meta))
}

/// Backward-compatible wrapper around `maybe_spill_payload_with_meta`.
pub fn maybe_spill_payload(event_id: &str, payload: &Value, blobs_dir: &Path) -> Value {
    maybe_spill_payload_with_meta(event_id, payload, blobs_dir).0
}

/// Safely reads an externalized blob log confined to `blobs_dir`.
pub fn read_blob_confined(raw_ref: &str, blobs_dir: &Path) -> Result<String, String> {
    let trimmed = raw_ref.trim();
    if trimmed.is_empty()
        || !trimmed.ends_with(".log")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
    {
        return Err("无效的日志引用路径".to_string());
    }
    let root = std::fs::canonicalize(blobs_dir).map_err(|e| format!("日志目录不可用: {e}"))?;
    let candidate = blobs_dir.join(trimmed);
    if candidate.is_symlink() {
        return Err("拒绝访问符号链接日志".to_string());
    }
    let target = std::fs::canonicalize(&candidate).map_err(|e| format!("日志不存在: {e}"))?;
    if !target.starts_with(&root) {
        return Err("拒绝访问越界路径".to_string());
    }
    std::fs::read_to_string(&target).map_err(|e| format!("读取日志失败: {e}"))
}

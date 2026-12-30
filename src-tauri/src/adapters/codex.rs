//! Codex CLI headless adapter (`codex app-server --stdio`).
//! Maps Codex JSON-RPC events onto Kerb's unified HarnessEvent bus with
//! Shadow Checkpoints, QuotaTracker, Vault Guard, and 3-sentence summaries.

use crate::adapters::opencode_acp::AcpSpawnConfig;
use crate::adapters::{
    emit_quota_breach_card, resolve_named_binary, AdapterCapabilities, AdapterRunContext,
    AgentAdapter, TurnOutcome,
};
use crate::attention::evaluate_toast;
use crate::coordinator;
use crate::event_hub::EventHub;
use crate::protocol::{
    new_id, EventKind, EventSource, GlobalSettings, HubEnvelope, NewEvent,
};
use crate::quota::{self, QuotaBreach, QuotaLimits, QuotaTracker};
use crate::security::{sandbox, vault_guard};
use crate::store::EventStore;
use crate::worktree;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

pub struct CodexAdapter;

#[async_trait::async_trait]
impl AgentAdapter for CodexAdapter {
    fn kind(&self) -> &'static str {
        "codex"
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            adapter_kind: "codex".to_string(),
            supports_acp: false,
            supports_session_resume: true,
            supports_permission_prompts: true,
        }
    }

    fn probe_binary(&self, override_path: Option<&str>) -> Option<PathBuf> {
        resolve_codex_binary(override_path)
    }

    fn build_spawn(
        &self,
        binary: PathBuf,
        worktree_path: PathBuf,
        prompt: &str,
        session_id: Option<&str>,
        project_id: &str,
        settings: &GlobalSettings,
    ) -> AcpSpawnConfig {
        let mut cfg = build_codex_spawn(
            binary.clone(),
            worktree_path.clone(),
            prompt,
            session_id,
            false,
            settings.macos_sandbox_enabled,
        );
        cfg.env = sandbox::build_spawn_env(
            &binary,
            &worktree_path,
            project_id,
            settings.share_package_caches,
            &settings.cargo_target_strategy,
        );
        cfg
    }

    async fn run_turn(&self, ctx: AdapterRunContext) -> Result<TurnOutcome, String> {
        run_codex_turn(ctx).await
    }
}

pub fn resolve_codex_binary(override_bin: Option<&str>) -> Option<PathBuf> {
    resolve_named_binary(override_bin, "KERB_CODEX_BIN", &["codex"])
}

pub fn build_codex_spawn(
    program: PathBuf,
    worktree_path: PathBuf,
    _prompt: &str,
    _session_id: Option<&str>,
    share_caches: bool,
    macos_sandbox: bool,
) -> AcpSpawnConfig {
    let args = vec!["app-server".into(), "--stdio".into()];
    let env = sandbox::build_cache_env(&worktree_path, share_caches);
    let (wrapped_prog, wrapped_args) =
        sandbox::wrap_with_macos_sandbox(program, args, &worktree_path, macos_sandbox);

    AcpSpawnConfig {
        program: wrapped_prog,
        args: wrapped_args,
        cwd: worktree_path,
        env,
    }
}

fn emit_event(store: &EventStore, hub: &EventHub, new_ev: NewEvent) {
    if let Ok((event, task)) = store.append_event(new_ev) {
        let toast = evaluate_toast(&event, task.as_ref());
        hub.publish(HubEnvelope {
            event: event.clone(),
            task: task.clone(),
            toast,
        });
        coordinator::report_task_transition(store, hub, &event, task.as_ref());
    }
}

fn truncate_cmd(s: &str, max_chars: usize) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max_chars {
        one_line
    } else {
        let mut out: String = one_line.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn change_paths(item: &Value) -> Vec<String> {
    item["changes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["path"].as_str().map(str::to_owned))
        .collect()
}

async fn send(stdin: &mut tokio::process::ChildStdin, value: Value) -> Result<(), String> {
    let line = format!("{value}\n");
    tokio::time::timeout(
        std::time::Duration::from_secs(5),
        stdin.write_all(line.as_bytes()),
    )
    .await
    .map_err(|_| "Codex 写入超时")?
    .map_err(|e| format!("Codex 写入失败: {e}"))
}

fn normalize_permission_policy(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "strict" => "strict",
        "bypass" => "bypass",
        _ => "guardrail",
    }
}

fn approval_payload(
    card: &str,
    params: &Value,
    risk: Option<&vault_guard::VaultRisk>,
    command: Option<&str>,
    detail: &str,
    wants_escalation: bool,
) -> Value {
    let data = risk.is_some_and(|r| r.category == "data_guard");
    let mut actions = vec![];
    if data {
        actions.push(json!({
            "id": "sample_rewrite",
            "label": "拒绝并改抽样",
            "key": "Y",
            "style": "primary"
        }));
    }
    let can_accept = params["availableDecisions"]
        .as_array()
        .is_none_or(|a| a.iter().any(|x| x == "accept"));
    if can_accept {
        actions.push(json!({
            "id": "allow_once",
            "label": "仅批准本次请求",
            "key": if data { "E" } else { "Y" },
            "style": if data { "" } else { "primary" }
        }));
        if risk.is_some() && !data && !wants_escalation {
            actions.push(json!({
                "id": "allow_task",
                "label": "本任务同类放行",
                "key": "E",
                "style": ""
            }));
        }
    }
    actions.push(json!({
        "id": "reject",
        "label": "拒绝本次请求",
        "key": "N",
        "style": "ghost"
    }));
    let summary = if wants_escalation {
        "Codex 请求额外权限，请核对是否允许脱离沙盒重试"
    } else {
        risk.map_or("Codex 请求执行权限", |r| r.reason.as_str())
    };
    json!({
        "card_id": card,
        "kind": "permission",
        "live_request": true,
        "command": command,
        "vault_rule": risk.map(|r| &r.rule_key),
        "summary": summary,
        "context_preview": detail,
        "actions": actions
    })
}

async fn run_codex_turn(ctx: AdapterRunContext) -> Result<TurnOutcome, String> {
    let AdapterRunContext {
        task,
        spawn,
        store,
        hub,
        prompt,
        pending_decisions,
        vault_approvals,
        sampling,
        mut cancel_rx,
        mut steer_rx,
        verify_rework_remaining,
        verify_rework_round,
    } = ctx;
    let permission_policy = normalize_permission_policy(
        &store.get_global_settings().permission_policy,
    );
    let use_read_only = permission_policy == "strict"
        || matches!(task.task_template.as_deref(), Some("data" | "brief"));
    let req_sandbox = if use_read_only {
        "read-only"
    } else {
        "workspace-write"
    };
    let expected_sandbox_type = if use_read_only {
        "readOnly"
    } else {
        "workspaceWrite"
    };
    if worktree::is_real_worktree(&spawn.cwd.to_string_lossy()) {
        let existing = store.list_checkpoints(&task.id).unwrap_or_default();
        let prev_oid = existing.last().map(|c| c.git_tree_oid.clone());
        let cp_id = new_id();
        if let Ok(snap) = worktree::checkpoint::capture_shadow_checkpoint(
            &spawn.cwd,
            &task.id,
            &cp_id,
            prev_oid.as_deref(),
        ) {
            if prev_oid.as_deref() != Some(snap.git_tree_oid.as_str()) {
                emit_event(
                    &store,
                    &hub,
                    NewEvent {
                        task_id: Some(task.id.clone()),
                        project_id: task.project_id.clone(),
                        source: EventSource::Harness,
                        kind: EventKind::CheckpointCreated,
                        payload: json!({
                            "checkpoint_id": cp_id,
                            "sequence_num": (existing.len() + 1) as i64,
                            "label": "开始修改前",
                            "git_tree_oid": snap.git_tree_oid,
                            "session_anchor": task.session_id.clone(),
                            "changed_files_count": snap.changed_files_count,
                            "disk_delta_bytes": snap.disk_delta_bytes
                        }),
                    },
                );
            }
        }
    }

    let mut cmd = Command::new(&spawn.program);
    cmd.args(&spawn.args)
        .current_dir(&spawn.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in &spawn.env {
        cmd.env(k, v);
    }

    let mut child = super::process::ManagedChild::spawn(&mut cmd).map_err(|e| {
        let msg = format!("启动 Codex 子进程失败 ({}): {e}", spawn.program.display());
        emit_event(
            &store,
            &hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Harness,
                kind: EventKind::Error,
                payload: json!({
                    "card_id": new_id(),
                    "kind": "error",
                    "summary": msg,
                    "context_preview": "",
                    "actions": [{ "id": "dismiss", "label": "知道了", "key": "N", "style": "ghost" }]
                }),
            },
        );
        msg
    })?;

    let stdout = child
        .stdout
        .take()
        .ok_or("failed to capture codex stdout")?;
    let stderr = child
        .stderr
        .take()
        .ok_or("failed to capture codex stderr")?;

    let stderr_tail: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
    let stderr_bg = stderr_tail.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(mut q) = stderr_bg.lock() {
                if q.len() >= 20 {
                    q.pop_front();
                }
                q.push_back(line);
            }
        }
    });

    let mut lines = BufReader::new(stdout).lines();
    let custom_vault = crate::security::vault_guard::GuardRules::load(&store, &task.project_id)?;
    let baseline = worktree::estimate_dir_bytes(&spawn.cwd, 6);
    let mut quota = QuotaTracker::new(
        QuotaLimits {
            disk_limit_bytes: task.quota_disk_limit_bytes,
            command_timeout_secs: task.quota_timeout_secs,
            max_consecutive_errors: task.quota_max_errors,
        },
        baseline,
    );
    let mut tool_items: Vec<Value> = Vec::new();
    let mut assistant_text = String::new();
    let flush_batch = |items: &mut Vec<Value>| {
        if items.is_empty() {
            return;
        }
        let count = items.len();
        let total_ms: i64 = items
            .iter()
            .filter_map(|it| it.get("duration_ms").and_then(Value::as_i64))
            .sum();
        let taken = std::mem::take(items);
        emit_event(
            &store,
            &hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Other("adapter:codex".to_string()),
                kind: EventKind::ToolCallBatch,
                payload: json!({
                    "count": count,
                    "label": format!("{count:02} TOOLS · codex"),
                    "duration_ms": total_ms,
                    "summary": format!("codex exec×{count}"),
                    "items": taken
                }),
            },
        );
    };

    let mut stdin = child.stdin.take().ok_or("Codex 缺少 stdin")?;
    send(
        &mut stdin,
        json!({
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": {
                    "name": "kerb",
                    "title": "Kerb",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        }),
    )
    .await?;
    let mut expected = 1;
    let mut next_req_id: u64 = 4;
    let mut steered_ids: HashSet<u64> = HashSet::new();
    let mut user_steered_ids: HashSet<u64> = HashSet::new();
    let mut pending_steers: VecDeque<String> = VecDeque::new();
    let mut thread = String::new();
    let mut turn = String::new();
    let mut last_activity = Instant::now();
    let mut approved = HashSet::new();
    let mut started: HashMap<String, Value> = HashMap::new();
    let mut batch_index = 0;
    let mut completed = false;
    let mut final_answer = false;
    let mut tick = tokio::time::interval(std::time::Duration::from_millis(250));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut disk_at = Instant::now();
    let disk_period = std::time::Duration::from_millis(
        if task.quota_disk_limit_bytes < 10 * 1024 * 1024 {
            500
        } else {
            2000
        },
    );
    let soft_limit =
        quota::soft_slow_limit_secs(task.task_template.as_deref(), task.quota_timeout_secs);
    let publish = |kind, payload| {
        emit_event(
            &store,
            &hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Other("adapter:codex".into()),
                kind,
                payload,
            },
        )
    };
    loop {
        let raw = tokio::select! {
            biased;
            _ = cancel_rx.recv() => {
                let _ = child.kill().await;
                return Ok(TurnOutcome::default());
            }
            steer_opt = steer_rx.recv() => {
                if let Some(text) = steer_opt {
                    let clean = text.trim();
                    if !clean.is_empty() {
                        if !thread.is_empty() && !turn.is_empty() {
                            let steer_id = next_req_id;
                            next_req_id += 1;
                            user_steered_ids.insert(steer_id);
                            publish(
                                EventKind::Message,
                                json!({ "role": "user", "text": clean, "steered": true }),
                            );
                            publish(
                                EventKind::StateChanged,
                                json!({ "to": "running", "stage": "已注入纠偏指令..." }),
                            );
                            if send(
                                &mut stdin,
                                json!({
                                    "id": steer_id,
                                    "method": "turn/steer",
                                    "params": {
                                        "threadId": thread,
                                        "expectedTurnId": turn,
                                        "input": [{ "type": "text", "text": clean }]
                                    }
                                }),
                            )
                            .await
                            .is_err()
                            {
                                user_steered_ids.remove(&steer_id);
                            }
                            last_activity = Instant::now();
                        } else {
                            pending_steers.push_back(clean.to_string());
                        }
                    }
                }
                continue;
            }
            _ = tick.tick() => {
                let elapsed = last_activity.elapsed().as_secs() as i64;
                let mut breach = quota.check_timeout();
                if quota.is_idle() && task.quota_timeout_secs > 0 && elapsed >= task.quota_timeout_secs {
                    breach = Some(QuotaBreach::CommandTimeout {
                        tool: "Codex 无响应".into(),
                        elapsed_secs: elapsed,
                        limit_secs: task.quota_timeout_secs,
                    });
                }
                if breach.is_none() && disk_at.elapsed() >= disk_period {
                    disk_at = Instant::now();
                    breach = quota.check_disk_delta(&spawn.cwd);
                }
                if let Some(b) = breach {
                    let _ = child.kill().await;
                    flush_batch(&mut tool_items);
                    emit_quota_breach_card(&store, &hub, &task, b);
                    return Ok(TurnOutcome::default());
                }
                if let Some((id, tool, elapsed)) = quota.check_slow_command(soft_limit) {
                    let token = sampling.arm(&id);
                    publish(
                        EventKind::QuotaWarning,
                        json!({
                            "kind": "slow_query",
                            "tool": tool,
                            "elapsed_secs": elapsed,
                            "sampling_token": token,
                            "call_id": id,
                            "turn_id": turn,
                            "summary": format!("SQL 已运行 {elapsed}s，可停止本轮并改用分区抽样。")
                        }),
                    );
                }
                continue;
            }
            line = lines.next_line() => line.map_err(|e| e.to_string())?,
        };
        let Some(raw) = raw else { break };
        let msg: Value =
            serde_json::from_str(&raw).map_err(|e| format!("Codex 协议错误: {e}"))?;
        let method = msg["method"].as_str().unwrap_or("");
        let params = &msg["params"];
        if method.is_empty() {
            if msg["id"]
                .as_u64()
                .is_some_and(|rid| user_steered_ids.remove(&rid))
            {
                if !msg["error"].is_null() {
                    publish(
                        EventKind::StateChanged,
                        json!({ "to": "running", "stage": "纠偏未生效（当前回合可能即将结束）" }),
                    );
                }
                continue;
            }
            if msg["id"].as_u64().is_some_and(|rid| steered_ids.remove(&rid)) {
                if !msg["error"].is_null() {
                    return Err("原操作已拒绝，Codex 未接受抽样指令".into());
                }
                continue;
            }
            if msg["id"] != expected || expected > 3 {
                continue;
            }
            if !msg["error"].is_null() {
                return Err(format!("Codex 请求失败: {}", msg["error"]));
            }
            let result = &msg["result"];
            match expected {
                1 => {
                    send(&mut stdin, json!({ "method": "initialized" })).await?;
                    let mut args = json!({
                        "cwd": spawn.cwd,
                        "approvalPolicy": "untrusted",
                        "approvalsReviewer": "user",
                        "sandbox": req_sandbox
                    });
                    let method = if let Some(sid) = &task.session_id {
                        args["threadId"] = json!(sid);
                        "thread/resume"
                    } else {
                        "thread/start"
                    };
                    send(
                        &mut stdin,
                        json!({ "id": 2, "method": method, "params": args }),
                    )
                    .await?;
                }
                2 => {
                    if result["approvalPolicy"] != "untrusted"
                        || result["approvalsReviewer"] != "user"
                        || result["sandbox"]["type"] != expected_sandbox_type
                    {
                        return Err("Codex 未启用预期的沙盒和人工审批策略，已停止".into());
                    }
                    thread = result["thread"]["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("Codex 缺少 thread id")?
                        .to_owned();
                    if task.session_id.as_ref().is_some_and(|s| s != &thread) {
                        return Err("Codex 恢复了错误会话".into());
                    }
                    store
                        .set_task_session_id(&task.id, &thread)
                        .map_err(|e| e.to_string())?;
                    send(
                        &mut stdin,
                        json!({
                            "id": 3,
                            "method": "turn/start",
                            "params": {
                                "threadId": thread,
                                "input": [{ "type": "text", "text": prompt }]
                            }
                        }),
                    )
                    .await?;
                }
                _ => {
                    turn = result["turn"]["id"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("Codex 缺少 turn id")?
                        .to_owned();
                    while let Some(clean) = pending_steers.pop_front() {
                        let steer_id = next_req_id;
                        next_req_id += 1;
                        user_steered_ids.insert(steer_id);
                        publish(
                            EventKind::Message,
                            json!({ "role": "user", "text": clean, "steered": true }),
                        );
                        publish(
                            EventKind::StateChanged,
                            json!({ "to": "running", "stage": "已注入纠偏指令..." }),
                        );
                        let _ = send(
                            &mut stdin,
                            json!({
                                "id": steer_id,
                                "method": "turn/steer",
                                "params": {
                                    "threadId": thread,
                                    "expectedTurnId": turn,
                                    "input": [{ "type": "text", "text": clean }]
                                }
                            }),
                        )
                        .await;
                    }
                }
            }
            expected += 1;
            last_activity = Instant::now();
            continue;
        }
        if !msg["id"].is_null() {
            if turn.is_empty()
                || params["threadId"] != thread
                || params["turnId"] != turn
                || !matches!(
                    method,
                    "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
                )
            {
                send(
                    &mut stdin,
                    json!({
                        "id": msg["id"],
                        "error": { "code": -32601, "message": "Unsupported approval request" }
                    }),
                )
                .await?;
                continue;
            }
            let id = params["itemId"].as_str().ok_or("审批缺少 itemId")?;
            let item = started.get(id).unwrap_or(&Value::Null);
            let command = params["command"].as_str();
            let paths = change_paths(item);
            let file = method == "item/fileChange/requestApproval";
            let risk = custom_vault.inspect(
                if file { "write_file" } else { "bash" },
                command,
                &paths,
                &spawn.cwd,
            );
            let detail = format!(
                "{}\n工作目录 {}\n{}\n额外权限 {}",
                command
                    .map(str::to_owned)
                    .unwrap_or_else(|| paths.join("\n")),
                params["cwd"].as_str().unwrap_or(&task.worktree_path),
                params["reason"].as_str().unwrap_or(""),
                params["additionalPermissions"]
            );
            if (!file && command.is_none_or(|s| s.trim().is_empty()))
                || (file && paths.is_empty())
                || !params["grantRoot"].is_null()
                || detail.len() > 48000
            {
                send(
                    &mut stdin,
                    json!({ "id": msg["id"], "result": { "decision": "decline" } }),
                )
                .await?;
                continue;
            }
            let wants_escalation = !params["approvalId"].is_null()
                || !params["additionalPermissions"].is_null()
                || params["reason"]
                    .as_str()
                    .is_some_and(|r| r.contains("without sandbox"));
            let can_accept = params["availableDecisions"]
                .as_array()
                .is_none_or(|a| a.iter().any(|x| x == "accept"));
            let rule_key = risk.as_ref().map(|r| r.rule_key.as_str());
            if let Some(pat) = risk.as_ref().and_then(vault_guard::VaultRisk::dna_deny_pattern) {
                crate::harness::dna::increment_rule_hit(
                    &store,
                    &task.project_id,
                    "guard_deny",
                    pat,
                );
                publish(
                    EventKind::StateChanged,
                    json!({
                        "to": "running",
                        "stage": format!(
                            "已按学习习惯拦截：{}",
                            truncate_cmd(command.unwrap_or("受限操作"), 40)
                        )
                    }),
                );
                send(
                    &mut stdin,
                    json!({ "id": msg["id"], "result": { "decision": "decline" } }),
                )
                .await?;
                last_activity = Instant::now();
                continue;
            }
            let learned_allow_match = if risk.is_none() && !wants_escalation {
                custom_vault.matches_learned_allow(command)
            } else {
                None
            };
            let task_granted = rule_key.is_some_and(|rk| {
                vault_approvals.is_allowed(&task.id, rk)
                    || store.has_task_permission_grant(&task.id, rk)
            });
            let auto_approve = can_accept
                && (permission_policy == "bypass"
                    || (permission_policy == "guardrail" && risk.is_none() && !wants_escalation)
                    || learned_allow_match.is_some()
                    || (task_granted && !wants_escalation));
            if auto_approve {
                if let Some(pat) = learned_allow_match {
                    crate::harness::dna::increment_rule_hit(
                        &store,
                        &task.project_id,
                        "guard_allow",
                        &pat,
                    );
                }
                approved.insert(id.to_owned());
                quota.restart_command(id, command.unwrap_or("file_change"));
                publish(
                    EventKind::StateChanged,
                    json!({
                        "to": "running",
                        "stage": format!(
                            "已自动放行：{}",
                            truncate_cmd(command.unwrap_or("工作区文件变更"), 40)
                        )
                    }),
                );
                send(
                    &mut stdin,
                    json!({
                        "id": msg["id"],
                        "result": { "decision": "accept" }
                    }),
                )
                .await?;
                last_activity = Instant::now();
                continue;
            }
            let card = new_id();
            let (tx, rx) = tokio::sync::oneshot::channel();
            pending_decisions
                .lock()
                .map_err(|_| "审批不可用")?
                .insert(card.clone(), tx);
            flush_batch(&mut tool_items);
            publish(
                EventKind::DecisionRequired,
                approval_payload(&card, params, risk.as_ref(), command, &detail, wants_escalation),
            );
            let decision = tokio::select! {
                biased;
                _ = cancel_rx.recv() => {
                    let _ = child.kill().await;
                    Ok(None)
                }
                _ = child.wait() => Err("Codex 在等待审批时退出"),
                r = rx => r.map_err(|_| "审批已关闭"),
                _ = tokio::time::sleep(std::time::Duration::from_secs(
                    task.quota_timeout_secs.clamp(1, 300) as u64,
                )) => {
                    let _ = child.kill().await;
                    Err("审批超时，操作未获授权")
                }
            };
            pending_decisions
                .lock()
                .map_err(|_| "审批不可用")?
                .remove(&card);
            let Some(action) = decision? else {
                return Ok(TurnOutcome {
                    cancelled: true,
                    ..Default::default()
                });
            };
            let accept = action == "allow_once" || action == "allow_task";
            if action == "allow_task" {
                if let Some(rk) = rule_key {
                    vault_approvals.allow_for_task(&task.id, rk);
                    let _ = store.record_permission_grant(&task.id, "task_session", rk);
                }
            }
            if accept {
                approved.insert(id.to_owned());
                quota.restart_command(id, command.unwrap_or("file_change"));
            } else {
                quota.clear_in_flight(id);
            }
            if action == "sample_rewrite" {
                let steer_id = next_req_id;
                next_req_id += 1;
                steered_ids.insert(steer_id);
                send(
                    &mut stdin,
                    json!({
                        "id": steer_id,
                        "method": "turn/steer",
                        "params": {
                            "threadId": thread,
                            "expectedTurnId": turn,
                            "input": [{ "type": "text", "text": crate::commands::SAMPLE_PROMPT }]
                        }
                    }),
                )
                .await?;
            }
            send(
                &mut stdin,
                json!({
                    "id": msg["id"],
                    "result": { "decision": if accept { "accept" } else { "decline" } }
                }),
            )
            .await?;
            last_activity = Instant::now();
            continue;
        }
        if turn.is_empty() || params["threadId"] != thread {
            continue;
        }
        if method == "turn/completed" && params["turn"]["id"] == turn {
            if params["turn"]["status"] != "completed" || !params["turn"]["error"].is_null() {
                return Err(format!("Codex 回合未成功: {}", params["turn"]["error"]));
            }
            if !started.is_empty() || !final_answer {
                return Err("Codex 缺少最终回复或工具仍未结束".into());
            }
            completed = true;
            break;
        }
        if params["turnId"] != turn {
            continue;
        }
        last_activity = Instant::now();
        let item = &params["item"];
        let kind = item["type"].as_str().unwrap_or("");
        let id = item["id"].as_str().unwrap_or("");
        if method == "item/started" && matches!(kind, "commandExecution" | "fileChange") {
            started.insert(id.to_owned(), item.clone());
            final_answer = false;
            if let Some(cmd) = item["command"].as_str() {
                quota.on_command_start(id, cmd);
                publish(
                    EventKind::StateChanged,
                    json!({ "to": "running", "stage": format!("执行中：{}", truncate_cmd(cmd, 48)) }),
                );
            } else {
                quota.on_tool_start(id, kind);
            }
            continue;
        }
        if method != "item/completed" {
            continue;
        }
        if kind == "agentMessage" {
            if let Some(t) = item["text"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                flush_batch(&mut tool_items);
                assistant_text = t.to_owned();
                final_answer = item["phase"].is_null() || item["phase"] == "final_answer";
                batch_index += 1;
                publish(
                    EventKind::Message,
                    json!({
                        "role": "bot",
                        "text": t,
                        "batch_index": batch_index,
                        "progressive": true
                    }),
                );
            }
        } else if matches!(kind, "commandExecution" | "fileChange") {
            let original = started.remove(id).unwrap_or(Value::Null);
            let command = item["command"]
                .as_str()
                .or_else(|| original["command"].as_str());
            let paths = change_paths(item);
            if let Some(token) = sampling.finish(id) {
                publish(
                    EventKind::StateChanged,
                    json!({ "sampling_finished": token }),
                );
            }
            if !approved.remove(id)
                && item["status"] != "declined"
                && custom_vault
                    .inspect(
                        if kind == "fileChange" {
                            "write_file"
                        } else {
                            "bash"
                        },
                        command,
                        &paths,
                        &spawn.cwd,
                    )
                    .is_some()
            {
                let _ = child.kill().await;
                return Err(
                    "Codex 未请求预审，已尝试中止。操作可能已执行，请先核对结果，避免重复执行。"
                        .into(),
                );
            }
            let summary = command
                .map(str::to_owned)
                .unwrap_or_else(|| paths.join(", "));
            let failed = item["status"] != "completed"
                || item["exitCode"].as_i64().is_some_and(|v| v != 0);
            final_answer = false;
            tool_items.push(json!({
                "tool": kind,
                "summary": summary,
                "status": if failed { "err" } else { "ok" },
                "duration_ms": item["durationMs"].as_i64().unwrap_or(0)
            }));
            if let Some(b) = quota.on_tool_finish(id, kind, failed, &summary) {
                let _ = child.kill().await;
                flush_batch(&mut tool_items);
                emit_quota_breach_card(&store, &hub, &task, b);
                return Ok(TurnOutcome::default());
            }
            if tool_items.len() >= 3 {
                flush_batch(&mut tool_items);
            }
        }
    }
    flush_batch(&mut tool_items);
    drop(stdin);
    let Some(status) = child.finish_after_eof(&mut cancel_rx).await? else {
        return Ok(TurnOutcome::default());
    };
    let ok = status.success();
    if ok && !completed {
        return Err("Codex 输出提前结束，没有回合成功终态".into());
    }
    if ok {
        if worktree::is_real_worktree(&spawn.cwd.to_string_lossy()) {
            let existing = store.list_checkpoints(&task.id).unwrap_or_default();
            let prev_oid = existing.last().map(|c| c.git_tree_oid.clone());
            let cp_id = new_id();
            if let Ok(snap) = worktree::checkpoint::capture_shadow_checkpoint(
                &spawn.cwd,
                &task.id,
                &cp_id,
                prev_oid.as_deref(),
            ) {
                if prev_oid.as_deref() != Some(snap.git_tree_oid.as_str()) {
                    let latest_sid = store
                        .get_task(&task.id)
                        .ok()
                        .and_then(|t| t.session_id)
                        .or_else(|| task.session_id.clone());
                    emit_event(
                        &store,
                        &hub,
                        NewEvent {
                            task_id: Some(task.id.clone()),
                            project_id: task.project_id.clone(),
                            source: EventSource::Harness,
                            kind: EventKind::CheckpointCreated,
                            payload: json!({
                                "checkpoint_id": cp_id,
                                "sequence_num": (existing.len() + 1) as i64,
                                "label": "本轮修改完成",
                                "git_tree_oid": snap.git_tree_oid,
                                "session_anchor": latest_sid,
                                "changed_files_count": snap.changed_files_count,
                                "disk_delta_bytes": snap.disk_delta_bytes
                            }),
                        },
                    );
                }
            }
        }
        crate::harness::verify_gate::complete_turn_or_rework(
            &store,
            &hub,
            &task,
            &spawn.cwd,
            &assistant_text,
            verify_rework_remaining,
            verify_rework_round,
        )
        .await
    } else {
        let stderr_str = stderr_tail
            .lock()
            .map(|q| q.iter().cloned().collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        let (summary, excerpt) =
            coordinator::summarizer::summarize_failure("Codex 异常退出。", &stderr_str, &[]);
        emit_event(
            &store,
            &hub,
            NewEvent {
                task_id: Some(task.id.clone()),
                project_id: task.project_id.clone(),
                source: EventSource::Harness,
                kind: EventKind::Error,
                payload: json!({
                    "card_id": new_id(),
                    "kind": "error",
                    "summary": summary,
                    "context_preview": excerpt,
                    "actions": [
                        { "id": "retry", "label": "重试", "key": "Y", "style": "primary" },
                        { "id": "dismiss", "label": "暂缓", "key": "N", "style": "ghost" }
                    ]
                }),
            },
        );
        Err(summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::runtime::RuntimeManager;
    use crate::protocol::TaskState;
    use crate::quota::DEFAULT_DISK_LIMIT_BYTES;
    use std::process::Command as StdCommand;
    use std::time::Duration;

    #[tokio::test]
    async fn e2e_codex_server_turn_and_acceptance() {
        let tmp = std::env::temp_dir().join(format!("kerb-codex-{}", new_id()));
        let repo = tmp.join("repo");
        let wt_root = tmp.join("wt");
        let db_path = tmp.join("kerb.db");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = StdCommand::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "k@l"]);
        git(&["config", "user.name", "K"]);
        std::fs::write(repo.join("b.txt"), "old\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "init"]);
        let wt =
            worktree::create_worktree(&repo, "repo", "main", "kerb/codex-e2e", &wt_root).unwrap();

        let mock = tmp.join("mock-codex.mjs");
        std::fs::write(&mock,include_str!("../../tests/fixtures/codex_server.mjs")).unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let hub = Arc::new(EventHub::new(32));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store
            .create_project("repo", repo.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &proj.id,
                "Codex Task",
                TaskState::Running,
                "run",
                wt.path.to_str().unwrap(),
                "kerb/codex-e2e",
                "codex",
                None,
                DEFAULT_DISK_LIMIT_BYTES,
                600,
                3,
                0,
            )
            .unwrap();

        runtime
            .spawn_task_turn(
                task.clone(),
                "update b.txt".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string(),"edit".into()],
                    cwd: wt.path.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        let mut done = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
                if env.event.kind == EventKind::AcceptanceReady {
                    assert!(env.toast.is_none());
                    done = true;
                    break;
                }
            }
        }
        assert!(done, "expected acceptance_ready from Codex adapter");
        assert_eq!(
            store.get_task(&task.id).unwrap().session_id.as_deref(),
            Some("codex-t1")
        );
        assert_eq!(
            std::fs::read_to_string(wt.path.join("b.txt")).unwrap(),
            "new-codex\n"
        );

        let _ = worktree::remove_worktree(&repo, &wt.path, true);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn e2e_codex_progressive_batches_and_sql_guard() {
        let tmp = std::env::temp_dir().join(format!("kerb-codex-batch-{}", new_id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let db_path = tmp.join("kerb.db");
        let mock = tmp.join("mock-codex-batch.mjs");
        std::fs::write(&mock,include_str!("../../tests/fixtures/codex_server.mjs")).unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let hub = Arc::new(EventHub::new(64));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store
            .create_project("data-repo", tmp.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &proj.id,
                "Urgent SQL Brief",
                TaskState::Running,
                "run",
                tmp.to_str().unwrap(),
                "main",
                "codex",
                Some("brief"),
                DEFAULT_DISK_LIMIT_BYTES,
                90,
                3,
                0,
            )
            .unwrap();

        runtime
            .spawn_task_turn(
                task.clone(),
                "brief orders".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string(),"batches".into()],
                    cwd: tmp.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        let mut batches = Vec::new();
        let mut saw_acceptance = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(400), rx.recv()).await {
                if env.event.kind == EventKind::Message {
                    assert!(!saw_acceptance, "progressive batch must arrive before acceptance");
                    if let Some(idx) = env.event.payload.get("batch_index").and_then(Value::as_u64) {
                        batches.push((
                            idx,
                            env.event
                                .payload
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        ));
                    }
                } else if env.event.kind == EventKind::AcceptanceReady {
                    saw_acceptance = true;
                    break;
                }
            }
        }
        assert!(saw_acceptance, "expected acceptance_ready");
        assert_eq!(batches.len(), 2, "expected 2 progressive batch messages");
        assert_eq!(batches[0].0, 1);
        assert!(batches[0].1.contains("第1批"));
        assert_eq!(batches[1].0, 2);
        assert!(batches[1].1.contains("第2批"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn e2e_codex_denies_unbounded_sql_before_execution() {
        let tmp = std::env::temp_dir().join(format!("kerb-codex-sqlguard-{}", new_id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let db_path = tmp.join("kerb.db");
        let mock = tmp.join("mock-codex-slow-sql.mjs");
        std::fs::write(&mock,include_str!("../../tests/fixtures/codex_server.mjs")).unwrap();

        let store = Arc::new(EventStore::open(&db_path).unwrap());
        let hub = Arc::new(EventHub::new(64));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store
            .create_project("data-repo", tmp.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &proj.id,
                "Full Scan Guard",
                TaskState::Running,
                "run",
                tmp.to_str().unwrap(),
                "main",
                "codex",
                Some("data"),
                DEFAULT_DISK_LIMIT_BYTES,
                90,
                3,
                0,
            )
            .unwrap();

        let start = Instant::now();
        runtime
            .spawn_task_turn(
                task.clone(),
                "query orders".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string(),"guard".into()],
                    cwd: tmp.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();

        let mut blocked = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
                if env.event.kind == EventKind::DecisionRequired {
                    assert_eq!(
                        env.event.payload.get("vault_rule").and_then(Value::as_str),
                        Some("sql:unbounded_scan")
                    );
                    let actions = env.event.payload["actions"].as_array().unwrap();
                    assert!(actions.iter().any(|a| a["id"] == "sample_rewrite"));
                    assert!(!tmp.join("approved").exists());
                    let card=env.event.payload["card_id"].as_str().unwrap();
                    assert!(runtime.resolve_decision(card,"reject"));
                    assert!(!runtime.resolve_decision(card,"allow_once"));
                    blocked = true;
                    break;
                }
            }
        }
        assert!(blocked, "expected SQL approval request");
        assert!(start.elapsed() < Duration::from_secs(3));
        while runtime.is_task_running(&task.id) && start.elapsed()<Duration::from_secs(5){tokio::time::sleep(Duration::from_millis(10)).await;}
        assert!(!runtime.is_task_running(&task.id));
        assert!(!tmp.join("approved").exists());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    async fn run_codex_fixture(
        scenario: &str,
        timeout_secs: i64,
    ) -> (PathBuf, Arc<EventStore>, Arc<EventHub>, RuntimeManager, crate::protocol::Task) {
        let tmp = std::env::temp_dir().join(format!("kerb-codex-{scenario}-{}", new_id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let mock = tmp.join("codex_server.mjs");
        std::fs::write(&mock, include_str!("../../tests/fixtures/codex_server.mjs")).unwrap();
        let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
        let hub = Arc::new(EventHub::new(64));
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store
            .create_project("repo", tmp.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &proj.id,
                scenario,
                TaskState::Running,
                "run",
                tmp.to_str().unwrap(),
                "main",
                "codex",
                Some("data"),
                DEFAULT_DISK_LIMIT_BYTES,
                timeout_secs,
                3,
                0,
            )
            .unwrap();
        runtime
            .spawn_task_turn(
                task.clone(),
                "run".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string(), scenario.into()],
                    cwd: tmp.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();
        (tmp, store, hub, runtime, task)
    }

    async fn wait_task_idle(runtime: &RuntimeManager, task_id: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
        while runtime.is_task_running(task_id) && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(!runtime.is_task_running(task_id), "task {task_id} hung");
    }

    #[tokio::test]
    async fn e2e_codex_approval_timeout_exit_allow_once_and_steer() {
        // 1. Timeout without answering approval -> zero side effects & Failed
        let (tmp1, store1, _hub1, rt1, t1) = run_codex_fixture("guard", 1).await;
        wait_task_idle(&rt1, &t1.id).await;
        assert_eq!(store1.get_task(&t1.id).unwrap().state, TaskState::Failed);
        assert!(!tmp1.join("approved").exists());
        let _ = std::fs::remove_dir_all(&tmp1);

        // 2. Exit while waiting for approval -> zero side effects & Failed
        let (tmp2, store2, _hub2, rt2, t2) = run_codex_fixture("guard_exit", 10).await;
        wait_task_idle(&rt2, &t2.id).await;
        assert_eq!(store2.get_task(&t2.id).unwrap().state, TaskState::Failed);
        assert!(!tmp2.join("approved").exists());
        let _ = std::fs::remove_dir_all(&tmp2);

        // 3. allow_once on first request does not auto-approve second request
        let (tmp3, store3, hub3, rt3, t3) = run_codex_fixture("guard_twice", 10).await;
        let mut rx3 = hub3.subscribe();
        let mut cards = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while cards.len() < 2 && tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(300), rx3.recv()).await {
                if env.event.kind == EventKind::DecisionRequired {
                    let card_id = env.event.payload["card_id"].as_str().unwrap().to_string();
                    cards.push(card_id.clone());
                    let decision = if cards.len() == 1 {
                        "allow_once"
                    } else {
                        "reject"
                    };
                    assert!(rt3.resolve_decision(&card_id, decision));
                }
            }
        }
        wait_task_idle(&rt3, &t3.id).await;
        assert_eq!(cards.len(), 2, "must ask for approval twice");
        assert!(tmp3.join("approved-1").exists());
        assert!(!tmp3.join("approved-2").exists());
        assert_eq!(store3.get_task(&t3.id).unwrap().state, TaskState::Done);
        let _ = std::fs::remove_dir_all(&tmp3);

        // 4. sample_rewrite declines original and triggers turn/steer
        let (tmp4, store4, hub4, rt4, t4) = run_codex_fixture("guard_steer", 10).await;
        let mut rx4 = hub4.subscribe();
        let mut steered = false;
        let deadline4 = tokio::time::Instant::now() + Duration::from_secs(5);
        while !steered && tokio::time::Instant::now() < deadline4 {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(300), rx4.recv()).await {
                if env.event.kind == EventKind::DecisionRequired {
                    let card_id = env.event.payload["card_id"].as_str().unwrap();
                    assert!(rt4.resolve_decision(card_id, "sample_rewrite"));
                    steered = true;
                }
            }
        }
        wait_task_idle(&rt4, &t4.id).await;
        assert!(steered);
        assert!(tmp4.join("steered").exists());
        assert!(!tmp4.join("approved").exists());
        assert_eq!(store4.get_task(&t4.id).unwrap().state, TaskState::Done);
        let _ = std::fs::remove_dir_all(&tmp4);
    }

    #[tokio::test]
    async fn e2e_codex_truncated_partial_and_turn_failed_never_accept() {
        for scenario in ["truncated", "partial", "turn_failed"] {
            let (tmp, store, _hub, rt, task) = run_codex_fixture(scenario, 10).await;
            wait_task_idle(&rt, &task.id).await;
            let detail = store.get_task_detail(&task.id).unwrap();
            assert_eq!(
                detail.task.state,
                TaskState::Failed,
                "scenario {scenario} must fail"
            );
            assert!(
                !detail
                    .events
                    .iter()
                    .any(|e| e.kind == EventKind::AcceptanceReady),
                "scenario {scenario} must never emit AcceptanceReady"
            );
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }

    #[tokio::test]
    async fn e2e_codex_four_short_commands_do_not_false_timeout() {
        let (tmp, store, _hub, rt, task) = run_codex_fixture("multi_short", 1).await;
        wait_task_idle(&rt, &task.id).await;
        assert_eq!(store.get_task(&task.id).unwrap().state, TaskState::Done);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn e2e_codex_guardrail_auto_approves_safe_and_remembers_allow_task() {
        // 1. Default guardrail policy auto-approves safe command with zero DecisionRequired cards
        let (tmp1, store1, _hub1, rt1, t1) = run_codex_fixture("auto_safe", 10).await;
        wait_task_idle(&rt1, &t1.id).await;
        let detail1 = store1.get_task_detail(&t1.id).unwrap();
        assert_eq!(detail1.task.state, TaskState::Done);
        assert!(tmp1.join("approved").exists(), "safe command must be auto-approved");
        assert!(
            !detail1.events.iter().any(|e| e.kind == EventKind::DecisionRequired),
            "guardrail must not prompt on safe command"
        );
        let _ = std::fs::remove_dir_all(&tmp1);

        // 2. Risky rm -rf prompts once; allow_task auto-approves the second matching request
        let (tmp2, store2, hub2, rt2, t2) = run_codex_fixture("guard_allow_task", 10).await;
        let mut rx2 = hub2.subscribe();
        let mut card_count = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if !rt2.is_task_running(&t2.id) && card_count >= 1 {
                break;
            }
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(200), rx2.recv()).await {
                if env.event.kind == EventKind::DecisionRequired {
                    card_count += 1;
                    let card_id = env.event.payload["card_id"].as_str().unwrap();
                    let actions = env.event.payload["actions"].as_array().unwrap();
                    assert!(
                        actions.iter().any(|a| a["id"] == "allow_task"),
                        "risky non-data command must offer allow_task"
                    );
                    assert!(rt2.resolve_decision(card_id, "allow_task"));
                }
            }
        }
        wait_task_idle(&rt2, &t2.id).await;
        assert_eq!(card_count, 1, "second risky request must be auto-approved");
        assert!(tmp2.join("approved-1").exists());
        assert!(tmp2.join("approved-2").exists());
        assert!(store2.has_task_permission_grant(&t2.id, "cmd:rm_rf"));
        assert_eq!(store2.get_task(&t2.id).unwrap().state, TaskState::Done);
        let _ = std::fs::remove_dir_all(&tmp2);
    }

    #[tokio::test]
    async fn e2e_codex_strict_policy_prompts_on_safe_command() {
        let tmp = std::env::temp_dir().join(format!("kerb-codex-strict-{}", new_id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let mock = tmp.join("codex_server.mjs");
        std::fs::write(&mock, include_str!("../../tests/fixtures/codex_server.mjs")).unwrap();
        let store = Arc::new(EventStore::open(&tmp.join("kerb.db")).unwrap());
        let mut s = store.get_global_settings();
        s.permission_policy = "strict".to_string();
        store.save_global_settings(&s).unwrap();
        let hub = Arc::new(EventHub::new(64));
        let mut rx = hub.subscribe();
        let runtime = RuntimeManager::new(store.clone(), hub.clone());
        let proj = store.create_project("repo", tmp.to_str().unwrap(), "main", "").unwrap();
        let task = store
            .insert_task_row_full(
                &proj.id,
                "strict-safe",
                TaskState::Running,
                "run",
                tmp.to_str().unwrap(),
                "main",
                "codex",
                Some("feat"),
                DEFAULT_DISK_LIMIT_BYTES,
                10,
                3,
                0,
            )
            .unwrap();
        runtime
            .spawn_task_turn(
                task.clone(),
                "run".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string(), "auto_safe".into()],
                    cwd: tmp.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();
        let mut prompted = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(env)) = tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
                if env.event.kind == EventKind::DecisionRequired {
                    prompted = true;
                    let card_id = env.event.payload["card_id"].as_str().unwrap();
                    assert!(runtime.resolve_decision(card_id, "allow_once"));
                    break;
                }
            }
        }
        wait_task_idle(&runtime, &task.id).await;
        assert!(prompted, "strict policy must prompt on safe command");
        assert!(tmp.join("approved").exists());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn e2e_codex_live_steer_sends_turn_steer_rpc() {
        let tmp = std::env::temp_dir().join(format!("kerb-codex-steer-{}", new_id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let mock = tmp.join("mock_codex.js");
        std::fs::write(
            &mock,
            r#"
const fs = require('node:fs');
const rl = require('node:readline').createInterface({ input: process.stdin });
const send = (m) => process.stdout.write(JSON.stringify(m) + '\n');
rl.on('line', (line) => {
  const m = JSON.parse(line);
  if (m.method === 'initialize') return send({ id: m.id, result: {} });
  if (m.method === 'thread/start') {
    return send({ id: m.id, result: {
      approvalPolicy: 'untrusted',
      approvalsReviewer: 'user',
      sandbox: { type: 'workspaceWrite' },
      thread: { id: 'thr-steer' }
    }});
  }
  if (m.method === 'turn/start') {
    send({ id: m.id, result: { turn: { id: 'turn-1' } } });
    return;
  }
  if (m.method === 'turn/steer') {
    fs.writeFileSync('steered.txt', m.params.input[0].text);
    send({ id: m.id, result: {} });
    send({ method: 'item/completed', params: { threadId: 'thr-steer', turnId: 'turn-1', item: { id: 'a1', type: 'agentMessage', phase: 'final_answer', text: 'steered ok' } } });
    send({ method: 'turn/completed', params: { threadId: 'thr-steer', turn: { id: 'turn-1', status: 'completed', error: null } } });
  }
});
"#,
        )
        .unwrap();

        let store = Arc::new(
            EventStore::open_with_blobs(&tmp.join("test.db"), tmp.join("blobs")).unwrap(),
        );
        let hub = Arc::new(EventHub::new(64));
        let runtime = crate::adapters::runtime::RuntimeManager::new(store.clone(), hub);
        let proj = store
            .create_project("demo", tmp.to_str().unwrap(), "main", "")
            .unwrap();
        let task = store
            .insert_task_row_full(
                &proj.id,
                "Steer Task",
                crate::protocol::TaskState::Running,
                "running",
                tmp.to_str().unwrap(),
                "kerb/steer",
                "codex",
                Some("feat"),
                DEFAULT_DISK_LIMIT_BYTES,
                10,
                3,
                0,
            )
            .unwrap();
        runtime
            .spawn_task_turn(
                task.clone(),
                "start".to_string(),
                Some(AcpSpawnConfig {
                    program: PathBuf::from("node"),
                    args: vec![mock.to_string_lossy().to_string()],
                    cwd: tmp.clone(),
                    env: Vec::new(),
                }),
            )
            .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        let delivered = runtime
            .steer_running_task(&task.id, "focus on tests".to_string())
            .unwrap();
        assert!(delivered, "codex must accept live steer");
        wait_task_idle(&runtime, &task.id).await;
        assert_eq!(
            std::fs::read_to_string(tmp.join("steered.txt")).unwrap(),
            "focus on tests"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

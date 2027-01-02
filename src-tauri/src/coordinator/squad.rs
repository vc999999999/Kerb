//! The task tree is authoritative. The first state event pins each checkout's
//! starting commit and the approved plan lives in the existing event stream.
use super::{append_and_broadcast, dispatch_plan_items_inner, publish_plan_proposed};
use crate::adapters::{
    normalize_adapter_kind, opencode_acp::AcpSpawnConfig, runtime::RuntimeManager,
};
use crate::event_hub::EventHub;
use crate::protocol::{
    new_id, EventKind, EventSource, HubEnvelope, NewEvent, PlanPreviewPayload, PlanTaskItem, Task,
    TaskState,
};
use crate::store::EventStore;
use crate::worktree;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

// One live Kerb process owns the DB. Serialize check -> create -> register
// against stop/steer for a given team, never across a wait for a subprocess.
pub(crate) fn lock(id: &str) -> Result<MutexGuard<'static, ()>, String> {
    static LOCKS: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let slot = id
        .bytes()
        .fold(0usize, |n, b| (n * 31 + b as usize) % LOCKS.len());
    LOCKS[slot].lock().map_err(|_| "小队控制锁不可用".into())
}

#[derive(Clone, Copy)]
pub(super) enum Seat<'a> {
    Lead(&'a [String]),
    Child {
        parent: &'a str,
        role: &'a str,
        base: Option<&'a str>,
    },
}

fn ctl() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name("kerb-ctl"))
        .filter(|p| p.is_file())
        .map(|p| format!("'{}'", p.display().to_string().replace('\'', "'\\''")))
        .unwrap_or_else(|| "kerb-ctl".into())
}

impl<'a> Seat<'a> {
    pub(super) fn role(self) -> &'a str {
        match self {
            Self::Lead(_) => "lead",
            Self::Child { role, .. } => role,
        }
    }
    pub(super) fn parent(self) -> Option<&'a str> {
        match self {
            Self::Lead(_) => None,
            Self::Child { parent, .. } => Some(parent),
        }
    }
    pub(super) fn base_ref(self) -> Option<&'a str> {
        match self {
            Self::Lead(_) => None,
            Self::Child { base, .. } => base,
        }
    }
    pub(super) fn phase(self) -> Option<&'static str> {
        matches!(self, Self::Lead(_)).then_some("scouting")
    }
    pub(super) fn initial_event(self, task: &Task, item: &PlanTaskItem) -> Result<Value, String> {
        let mut data = json!({"to":"running","stage":task.stage,"scope_hint":item.scope_hint,
            "assignment":item.title,"original_prompt":item.prompt});
        if !task.worktree_path.starts_with("demo://") {
            data["start_oid"] = json!(worktree::run_git_with_env(
                Path::new(&task.worktree_path),
                &["rev-parse", "HEAD"],
                None
            )
            .map_err(|e| e.to_string())?);
        }
        if let Self::Lead(pool) = self {
            data["pool"] = json!(pool);
        }
        Ok(data)
    }
    pub(super) fn instructions(self, task: &Task) -> String {
        let cli = ctl();
        match self {
            Self::Lead(pool) => format!(
                "你是只读 Lead（兼任独立审查会话），工程师池：{}。先只读检索仓库，核实真实路径和依赖。禁止改文件。\
                 通过终端执行 {cli} plan {} '[{{\"title\":\"任务名\",\"prompt\":\"工程目标和验证要求\",\"scope_hint\":\"src/path\"}}]' \
                 提交完整工程计划（JSON 数组必须整体用单引号包裹，不要改用双引号，否则其中的 $ 或反引号会被拒绝；路径可空，多个相对路径用逗号分隔）。成功后立即结束本轮，等人确认。原始需求：", pool[1..].join(", "), task.id),
            Self::Child{role:"reviewer",parent,base,..} => format!(
                "只读审查。执行 {cli} diff {parent} 并检查完整补丁；如有截断用 git diff 和源文件复核。确认 HEAD 为 {}。\
                 仅在通过时最后一行单独写 APPROVE {}，否则列出具体问题。不得修改代码。",base.unwrap_or_default(),base.unwrap_or_default()),
            _ => "只在独立工作区按计划修改、验证并提交到当前分支。不要合并、推送、切换分支或调用控制桥。自动返工时也必须提交修复。".into(),
        }
    }
}

pub(crate) fn initial(store: &EventStore, id: &str) -> Result<Value, String> {
    store
        .get_task_detail(id)
        .map_err(|e| e.to_string())?
        .events
        .into_iter()
        .find(|e| {
            e.source == EventSource::Harness
                && e.kind == EventKind::StateChanged
                && e.payload.get("assignment").is_some()
        })
        .map(|e| e.payload)
        .ok_or_else(|| "缺少小队启动记录".into())
}

pub(crate) fn lead(store: &EventStore, id: &str) -> Result<Task, String> {
    let t = store.get_task(id).map_err(|e| e.to_string())?;
    if t.squad_role.as_deref() != Some("lead")
        || t.parent_task_id.is_some()
        || t.state.is_hidden_archive()
    {
        return Err("无效或已归档的小队指挥官".into());
    }
    Ok(t)
}

pub(crate) fn transition(store: &EventStore, id: &str, from: &str, to: &str) -> Result<(), String> {
    if !store
        .set_squad_phase(id, from, to)
        .map_err(|e| e.to_string())?
    {
        return Err(format!("小队已停止或阶段已改变，要求阶段：{from}"));
    }
    Ok(())
}

fn stage(store: &EventStore, hub: &EventHub, t: &Task, text: &str) -> Result<Task, String> {
    append_and_broadcast(
        store,
        hub,
        NewEvent {
            task_id: Some(t.id.clone()),
            project_id: t.project_id.clone(),
            source: EventSource::Harness,
            kind: EventKind::StateChanged,
            payload: json!({"to":"running","stage":text}),
        },
    )?
    .task
    .ok_or_else(|| "小队不存在".into())
}

#[derive(Deserialize)]
pub struct Assignment {
    pub title: String,
    pub prompt: String,
    #[serde(default, alias = "scope")]
    pub scope_hint: String,
    pub adapter_kind: Option<String>,
    pub template: Option<String>,
}

fn paths(scope: &str) -> Result<Vec<&str>, String> {
    if scope.trim().is_empty() {
        return Ok(vec![]);
    }
    scope
        .split([',', '，', '\n'])
        .map(|s| {
            let path = s.trim().trim_end_matches('/');
            if path.contains(['\\', '*', '?', '[', ']', ':'])
                || path.split('/').any(|p| matches!(p, "" | "." | ".."))
            {
                return Err("范围必须是明确的仓库相对路径，不支持通配符".into());
            }
            Ok(path)
        })
        .collect()
}

fn validate(items: &[PlanTaskItem]) -> Result<(), String> {
    let mut titles = std::collections::HashSet::new();
    if items.is_empty() {
        return Err("计划不能为空".into());
    }
    for item in items {
        if item.prompt.trim().is_empty()
            || item.title.trim().is_empty()
            || !titles.insert(item.title.trim().to_lowercase())
        {
            return Err("计划需要非空、唯一的任务名和非空内容".into());
        }
        paths(&item.scope_hint)?;
    }
    Ok(())
}

pub fn propose(
    store: &EventStore,
    hub: &EventHub,
    id: &str,
    assignments: Vec<Assignment>,
) -> Result<Value, String> {
    let _guard = lock(id)?;
    let parent = lead(store, id)?;
    let start = initial(store, id)?;
    let settings = store.get_global_settings();
    let items: Vec<_> = assignments
        .into_iter()
        .map(|a| PlanTaskItem {
            id: new_id(),
            title: a.title.trim().into(),
            prompt: a.prompt,
            scope_hint: a.scope_hint,
            template: a.template,
            adapter_kind: a.adapter_kind,
            disk_limit_mb: settings.default_disk_limit_mb,
            timeout_secs: settings.default_timeout_secs,
            max_errors: settings.default_max_errors,
        })
        .collect();
    validate(&items)?;
    let plan = PlanPreviewPayload {
        plan_id: id.into(),
        original_prompt: start["original_prompt"]
            .as_str()
            .ok_or("缺少原始需求")?
            .into(),
        status: "pending".into(),
        items,
        conflict_notes: vec![],
    };
    transition(store, id, "scouting", "plan_pending")?;
    if let Err(err) = stage(store, hub, &parent, "等待确认小队计划")
        .and_then(|_| publish_plan_proposed(store, hub, &parent.project_id, &plan))
    {
        transition(store, id, "plan_pending", "scouting")?;
        return Err(err);
    }
    Ok(json!({"plan_id":id,"squad_phase":"plan_pending"}))
}

/// Only called by the user-facing Tauri command, never by the control bridge.
pub fn confirm(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    project: &str,
    id: &str,
    items: &[PlanTaskItem],
) -> Result<Task, String> {
    let _guard = lock(id)?;
    let parent = lead(store, id)?;
    if parent.project_id != project || runtime.is_task_running(id) {
        return Err("项目不匹配或侦察回合尚未退出".into());
    }
    validate(items)?;
    let start = initial(store, id)?;
    let cli = ctl();
    let prompt=format!("你是只读 Lead。原始需求：{}\n用户确认的工程计划：{}\n工程师池：{}，首席兼审查。\
        桥接命令的参数一律用单引号包裹，不要用双引号。\
        逐项执行 {cli} spawn --parent {id} --role engineer --title '计划原名' [--adapter 成员] [--base-ref 前序分支]。\
        用 {cli} wait 子任务ID... 等待；仅对未完成项继续等待。收到 interrupted_by_human 先处理人类指令。\
        用 {cli} diff 子任务ID 查补丁；失败或审查打回用 {cli} steer 子任务ID '修正要求' 并重新等待。\
        工程师全部提交且通过校验后，执行 {cli} spawn --parent {id} --role reviewer --title '审查'，系统会先汇总各提交。\
        等待审查，只有 review_approved 为 true 才能结束并总结，否则返工再审。无法自解则说明需要用户拍板的原因并结束本轮。",
        start["original_prompt"].as_str().unwrap_or_default(),json!(items),start["pool"]);
    transition(store, id, "plan_pending", "executing")?;
    let result = (|| {
        append_and_broadcast(
            store,
            hub,
            NewEvent {
                task_id: Some(id.into()),
                project_id: project.into(),
                source: EventSource::User,
                kind: EventKind::PlanConfirmed,
                payload: json!({"plan_id":id,"approved":items}),
            },
        )?;
        let current = stage(store, hub, &parent, "已确认计划，指挥官派工中")?;
        if !store.is_demo() {
            runtime.spawn_task_turn(current.clone(), prompt, None)?;
        }
        Ok(current)
    })();
    if result.is_err() {
        transition(store, id, "executing", "plan_pending")?;
    }
    result
}

fn approved(store: &EventStore, id: &str) -> Result<Vec<PlanTaskItem>, String> {
    let event = store
        .get_task_detail(id)
        .map_err(|e| e.to_string())?
        .events
        .into_iter()
        .rev()
        .find(|e| e.kind == EventKind::PlanConfirmed && e.source == EventSource::User)
        .ok_or("缺少用户确认的计划")?;
    serde_json::from_value(event.payload["approved"].clone()).map_err(|e| e.to_string())
}

fn check_active(
    store: &EventStore,
    runtime: &RuntimeManager,
    children: &[Task],
    role: &str,
    title: &str,
    scope: &str,
    except: Option<&str>,
) -> Result<(), String> {
    let scope = scope.to_lowercase();
    let proposed = paths(&scope)?;
    for t in children.iter().filter(|t| {
        Some(t.id.as_str()) != except
            && (t.state.is_active_background()
                || t.state == TaskState::Blocked
                || runtime.is_task_running(&t.id))
    }) {
        if t.squad_role.as_deref() != Some(role) || role == "reviewer" {
            return Err("审查与其他任务不能同时运行".into());
        }
        let meta = initial(store, &t.id)?;
        let old = meta["scope_hint"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase();
        if meta["assignment"]
            .as_str()
            .is_some_and(|s| s.trim().eq_ignore_ascii_case(title.trim()))
            || (!scope.is_empty() && old == scope)
        {
            return Err("同一席位已有相同任务或范围，禁止重复派发".into());
        }
        let existing = paths(&old)?;
        if proposed.is_empty()
            || existing.is_empty()
            || proposed.iter().any(|p| {
                existing
                    .iter()
                    .any(|q| Path::new(p).starts_with(q) || Path::new(q).starts_with(p))
            })
        {
            return Err("工程师范围重叠或未明确独立路径，请等待前序完成".into());
        }
    }
    Ok(())
}

pub(crate) fn acceptance(store: &EventStore, t: &Task) -> Result<Value, String> {
    store
        .get_task_detail(&t.id)
        .map_err(|e| e.to_string())?
        .events
        .into_iter()
        .rev()
        .find(|e| e.kind == EventKind::AcceptanceReady)
        .map(|e| e.payload)
        .ok_or_else(|| "缺少已验证的交付记录".into())
}

fn verified_head(store: &EventStore, t: &Task) -> Result<String, String> {
    if t.state != TaskState::Done {
        return Err(format!("{} 尚未完成", t.title));
    }
    let oid = worktree::squad_clean_head(Path::new(&t.worktree_path))?;
    if acceptance(store, t)?["head_oid"] != oid {
        return Err("工程师版本已变化，请重新验证".into());
    }
    Ok(oid)
}

fn prepare_review(
    store: &EventStore,
    parent: &Task,
    children: &[Task],
    items: &[PlanTaskItem],
) -> Result<String, String> {
    let wt = Path::new(&parent.worktree_path);
    let mut heads = Vec::new();
    for item in items {
        let engineer = children
            .iter()
            .rev()
            .filter(|t| t.squad_role.as_deref() == Some("engineer"))
            .find(|t| initial(store, &t.id).is_ok_and(|v| v["assignment"] == item.title.trim()))
            .ok_or_else(|| format!("{} 尚未派工", item.title))?;
        heads.push(verified_head(store, engineer)?);
    }
    for oid in heads {
        worktree::squad_integrate(wt, &oid)?;
    }
    worktree::squad_clean_head(wt)
}

pub struct Spawn<'a> {
    pub parent: &'a str,
    pub project: Option<&'a str>,
    pub role: &'a str,
    pub title: &'a str,
    pub adapter: Option<&'a str>,
    pub base: Option<&'a str>,
}

pub fn spawn(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    req: Spawn<'_>,
) -> Result<Task, String> {
    let id = req.parent;
    let _guard = lock(id)?;
    let parent = lead(store, id)?;
    if req.project.is_some_and(|p| p != parent.project_id) {
        return Err("子任务与指挥官不属于同一项目".into());
    }
    if parent.squad_phase.as_deref() != Some("executing") || !parent.state.is_active_background() {
        return Err(
            "小队不在 executing 阶段：请先在 Focus Deck 确认计划；已停止的小队不可重启".into(),
        );
    }
    let items = approved(store, id)?;
    let start = initial(store, id)?;
    let pool: Vec<String> =
        serde_json::from_value(start["pool"].clone()).map_err(|e| e.to_string())?;
    let children = store.list_children(id).map_err(|e| e.to_string())?;
    let mut base = req.base.filter(|s| !s.trim().is_empty()).map(str::to_owned);
    let mut item = match req.role {
        "engineer" => {
            let mut item = items
                .iter()
                .find(|i| i.title.trim() == req.title.trim())
                .cloned()
                .ok_or("任务不在已确认的计划中")?;
            item.title = item.title.trim().into();
            check_active(
                store,
                runtime,
                &children,
                req.role,
                &item.title,
                &item.scope_hint,
                None,
            )?;
            // A verified delivery is final. Spawning the same item again would start
            // a fresh branch from the default base and silently drop the reviewed
            // commits, so rework goes through `steer`. A failed attempt may be
            // started over.
            if children
                .iter()
                .rev()
                .filter(|t| t.squad_role.as_deref() == Some("engineer"))
                .any(|t| {
                    t.state == TaskState::Done
                        && initial(store, &t.id).is_ok_and(|v| v["assignment"] == item.title)
                })
            {
                return Err(format!(
                    "{} 已完成并通过校验，请用 steer 返工，不要重复派发",
                    item.title
                ));
            }
            let adapter = req
                .adapter
                .filter(|a| *a != "auto")
                .or(item.adapter_kind.as_deref())
                .or(pool.get(1).map(String::as_str))
                .ok_or("缺少工程师")?;
            let adapter = normalize_adapter_kind(adapter);
            if !pool.iter().skip(1).any(|s| s == adapter) {
                return Err("未选择该工程师".into());
            }
            item.adapter_kind = Some(adapter.into());
            if let Some(reference) = base.as_deref() {
                // Latest first, like prepare_review: a reworked engineer is the relay source.
                let source = children
                    .iter()
                    .rev()
                    .find(|t| {
                        t.squad_role.as_deref() == Some("engineer")
                            && (t.branch_name == reference
                                || acceptance(store, t).is_ok_and(|a| a["head_oid"] == reference))
                    })
                    .ok_or("接力基线必须是同队工程师的分支或已验证提交")?;
                base = Some(verified_head(store, source)?);
            }
            item
        }
        "reviewer" => {
            check_active(store, runtime, &children, req.role, req.title, "", None)?;
            let oid = prepare_review(store, &parent, &children, &items)?;
            if let Some(reference) = base.as_deref() {
                if reference != oid
                    && !children.iter().any(|t| {
                        t.branch_name == reference
                            && verified_head(store, t).is_ok_and(|s| s == oid)
                    })
                {
                    return Err("审查基线必须等于汇总后的版本".into());
                }
            }
            base = Some(oid);
            let mut item = items[0].clone();
            item.title = "审查完整补丁".into();
            item.prompt = format!("按用户确认的全部要求审查：{}", json!(items));
            item.adapter_kind = Some(parent.adapter_kind.clone());
            item.scope_hint.clear();
            item.template = None;
            transition(store, id, "executing", "reviewing")?;
            item
        }
        _ => return Err("squad_role 仅支持 engineer 或 reviewer".into()),
    };
    item.id = new_id();
    item.prompt = format!(
        "原始需求与全局约束：\n{}\n\n本席位目标：\n{}\n范围：{}",
        start["original_prompt"].as_str().unwrap_or_default(),
        item.prompt,
        item.scope_hint
    );
    let result = dispatch_plan_items_inner::<fn(&Task, usize) -> Option<AcpSpawnConfig>>(
        store,
        hub,
        runtime,
        &parent.project_id,
        &[item],
        None,
        None,
        Some(Seat::Child {
            parent: id,
            role: req.role,
            base: base.as_deref(),
        }),
    );
    if req.role == "reviewer" {
        if result.is_err() {
            transition(store, id, "reviewing", "executing")?;
        } else {
            stage(store, hub, &parent, "审查完整补丁中")?;
        }
    }
    result?.pop().ok_or_else(|| "未能创建子任务".into())
}

pub(crate) fn steer(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    task: &Task,
    body: &str,
) -> Result<(), String> {
    let id = task.parent_task_id.as_deref().ok_or("只能纠偏小队工程师")?;
    let _guard = lock(id)?;
    let parent = lead(store, id)?;
    if task.squad_role.as_deref() != Some("engineer")
        || !matches!(
            parent.squad_phase.as_deref(),
            Some("executing" | "reviewing")
        )
    {
        return Err("小队当前不可返工".into());
    }
    let children = store.list_children(id).map_err(|e| e.to_string())?;
    let meta = initial(store, &task.id)?;
    check_active(
        store,
        runtime,
        &children,
        "engineer",
        &task.title,
        meta["scope_hint"].as_str().unwrap_or_default(),
        Some(&task.id),
    )?;
    if parent.squad_phase.as_deref() == Some("reviewing") {
        transition(store, id, "reviewing", "executing")?;
        stage(store, hub, &parent, "工程师返工中")?;
    }
    if runtime.is_task_running(&task.id) {
        return runtime
            .steer_running_task(&task.id, body.into())?
            .then_some(())
            .ok_or_else(|| "请等待当前回合结束后重试".into());
    }
    super::resume_task_with_message(
        store,
        hub,
        runtime,
        &task.id,
        EventSource::Coordinator,
        body,
        "按指挥官要求返工中",
    )?;
    Ok(())
}

pub async fn stop(
    store: &EventStore,
    hub: &EventHub,
    runtime: &RuntimeManager,
    id: &str,
) -> Result<HubEnvelope, String> {
    let (parent, children, was_stopped) = {
        let _guard = lock(id)?;
        let parent = lead(store, id)?;
        let phase = parent.squad_phase.as_deref().ok_or("缺少小队阶段")?;
        let was_stopped = phase == "stopped";
        if !was_stopped {
            transition(store, id, phase, "stopped")?;
        }
        let children = store.list_children(id).map_err(|e| e.to_string())?;
        (parent, children, was_stopped)
    };
    for t in children.iter().chain([&parent]) {
        runtime.cancel_task(&t.id);
    }
    for t in children.iter().chain([&parent]) {
        runtime
            .wait_until_stopped(
                &t.id,
                Duration::from_secs(5),
                "小队进程尚未全部退出，无法确认停写",
            )
            .await?;
    }
    let stopped = |t: &Task| {
        append_and_broadcast(
            store,
            hub,
            NewEvent {
                task_id: Some(t.id.clone()),
                project_id: t.project_id.clone(),
                source: EventSource::User,
                kind: EventKind::StateChanged,
                payload: json!({"to":"failed","stage":"小队已停写"}),
            },
        )
    };
    let open = |t: &Task| t.state.is_active_background() || t.state == TaskState::Blocked;
    for child in children.iter().filter(|t| open(t)) {
        stopped(child)?;
    }
    // The first stop always closes the Lead, even from `ready`. A repeated stop
    // must not rewrite that terminal record; it only finishes members an
    // earlier timed-out attempt left open, and echoes the Lead's last event.
    if !was_stopped || open(&parent) {
        return stopped(&parent);
    }
    let event = store
        .get_task_detail(&parent.id)
        .map_err(|e| e.to_string())?
        .events
        .pop()
        .ok_or("缺少小队停写记录")?;
    Ok(HubEnvelope {
        event,
        task: store.get_task(&parent.id).ok(),
        toast: None,
    })
}

#![cfg(unix)]
use kerb_lib::{
    adapters::{opencode_acp::AcpSpawnConfig, runtime::RuntimeManager},
    coordinator::{self, classify_and_split_input, squad, CoordinatorAction, CoordinatorReply},
    event_hub::EventHub,
    harness::{dna, lead_bridge::start_lead_bridge, verify_gate},
    protocol::{
        new_id, EventKind, EventSource, HarnessRuleCreateInput, NewEvent, PlanPreviewPayload, Task,
        TaskState,
    },
    store::EventStore,
};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::Duration,
};

const INPUT: &str = "不要改协议\n1. 修复；并且补测试\n2. 检查前端、后端；顺便写文档";

#[test]
fn only_explicit_batch_may_split() {
    for message in [
        INPUT,
        "/bug 修复登录；补测试",
        "查进度",
        "  并行推进：A；B\n",
        "1. first\n2. second",
        "/planner A;B",
    ] {
        assert_eq!(
            classify_and_split_input(message),
            CoordinatorAction::DispatchTasks(vec![message.into()])
        );
    }
    assert_eq!(
        classify_and_split_input("/status"),
        CoordinatorAction::StatusQuery
    );
    assert!(matches!(
        classify_and_split_input("/plan A;B"),
        CoordinatorAction::PlanRequest(_)
    ));
    assert_eq!(
        classify_and_split_input("并行：A；B、C\nD;E"),
        CoordinatorAction::DispatchTasks(["A", "B", "C", "D", "E"].map(String::from).to_vec())
    );
}

fn send(sock: &Path, request: Value) -> Value {
    let mut stream = UnixStream::connect(sock).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    writeln!(stream, "{request}").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

async fn dispatch(store: &EventStore, hub: &EventHub, runtime: &RuntimeManager, pid: &str) -> Task {
    let CoordinatorReply::Tasks { mut tasks } = coordinator::handle_coordinator_chat_with_squad(
        store,
        hub,
        runtime,
        pid,
        INPUT,
        Some(&["claude_code".into(), "codex".into()]),
    )
    .await
    .unwrap() else {
        panic!("must start a lead")
    };
    assert_eq!(tasks.len(), 1);
    let lead = tasks.pop().unwrap();
    assert_eq!(lead.squad_role.as_deref(), Some("lead"));
    assert_eq!(lead.squad_phase.as_deref(), Some("scouting"));
    lead
}

fn pending(store: &EventStore, id: &str) -> PlanPreviewPayload {
    let plan = store
        .get_bootstrap_state()
        .unwrap()
        .coordinator_events
        .into_iter()
        .find(|e| e.kind == EventKind::PlanProposed && e.payload["plan_id"] == id)
        .expect("plan missing");
    let plan: PlanPreviewPayload = serde_json::from_value(plan.payload["plan"].clone()).unwrap();
    assert_eq!(plan.original_prompt, INPUT);
    plan
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn socket_guards_approval_overlap_duplicate_human_interrupt_and_stop() {
    let store = Arc::new(EventStore::demo().unwrap());
    let hub = Arc::new(EventHub::new(64));
    let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
    let sock = PathBuf::from(format!("/tmp/kerb-{}.sock", new_id()));
    let _bridge =
        start_lead_bridge(store.clone(), hub.clone(), runtime.clone(), sock.clone()).unwrap();
    let pid = store.list_projects().unwrap().remove(0).id;
    let lead = dispatch(&store, &hub, &runtime, &pid).await;
    let spawn = |title: &str| json!({"cmd":"spawn","parent_task_id":lead.id,"squad_role":"engineer","title":title});
    assert_eq!(send(&sock, spawn("A"))["ok"], false);
    assert_eq!(
        send(
            &sock,
            json!({"cmd":"plan","parent_task_id":lead.id,"items":[
                {"title":"A","prompt":"fix","scope_hint":"src"},
                {"title":"B","prompt":"overlap","scope_hint":"src/lib.rs"},
                {"title":"C","prompt":"independent","scope_hint":"tests"},
                {"title":"D","prompt":"unknown"}
            ]})
        )["ok"],
        true
    );
    assert_eq!(send(&sock, spawn("A"))["ok"], false);
    let plan = pending(&store, &lead.id);
    squad::confirm(&store, &hub, &runtime, &pid, &lead.id, &plan.items).unwrap();
    assert!(squad::confirm(&store, &hub, &runtime, &pid, &lead.id, &plan.items).is_err());
    let a = send(&sock, spawn("A"));
    assert_eq!(a["ok"], true, "{a}");
    assert_eq!(a["data"]["adapter_kind"], "codex");
    for title in ["A", "B", "D", "out of plan"] {
        assert_eq!(send(&sock, spawn(title))["ok"], false);
    }
    let c = send(&sock, spawn("C"));
    assert_eq!(c["ok"], true);
    let aid = a["data"]["id"].as_str().unwrap();
    let wait = json!({"cmd":"wait","task_ids":[aid,c["data"]["id"]],"timeout_secs":5});
    let waiter = tokio::task::spawn_blocking({
        let sock = sock.clone();
        move || send(&sock, wait)
    });
    for _ in 0..20 {
        if waiter.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
        coordinator::append_and_broadcast(
            &store,
            &hub,
            NewEvent {
                task_id: Some(lead.id.clone()),
                project_id: pid.clone(),
                source: EventSource::User,
                kind: EventKind::Message,
                payload: json!({"text":"暂停"}),
            },
        )
        .unwrap();
    }
    let interrupted = waiter.await.unwrap();
    assert_eq!(interrupted["data"]["interrupted_by_human"], true);
    assert_eq!(interrupted["data"]["timed_out"], false);
    assert_eq!(
        send(&sock, json!({"cmd":"stop_squad","parent_task_id":lead.id}))["ok"],
        true
    );
    assert_eq!(send(&sock, spawn("A"))["ok"], false);
    assert_eq!(
        send(
            &sock,
            json!({"cmd":"steer","task_id":aid,"message":"resume"})
        )["ok"],
        false
    );
    for id in [lead.id.as_str(), aid] {
        assert!(store
            .append_event(NewEvent {
                task_id: Some(id.into()),
                project_id: pid.clone(),
                source: EventSource::Coordinator,
                kind: EventKind::AcceptanceReady,
                payload: json!({})
            })
            .is_err());
        assert_eq!(store.get_task(id).unwrap().state, TaskState::Failed);
    }
}

/// A status query or an unrelated dispatch in the same project is not an
/// instruction to this squad. Only input addressed to the Lead or one of its
/// children may wake its wait, and it must carry that input's text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wait_wakes_only_for_addressed_human_input() {
    let store = Arc::new(EventStore::demo().unwrap());
    let hub = Arc::new(EventHub::new(64));
    let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
    let sock = PathBuf::from(format!("/tmp/kerb-{}.sock", new_id()));
    let _bridge =
        start_lead_bridge(store.clone(), hub.clone(), runtime.clone(), sock.clone()).unwrap();
    let pid = store.list_projects().unwrap().remove(0).id;
    let lead = dispatch(&store, &hub, &runtime, &pid).await;
    assert_eq!(
        send(
            &sock,
            json!({"cmd":"plan","parent_task_id":lead.id,"items":[
                {"title":"A","prompt":"fix","scope_hint":"src"}]})
        )["ok"],
        true
    );
    let plan = pending(&store, &lead.id);
    squad::confirm(&store, &hub, &runtime, &pid, &lead.id, &plan.items).unwrap();
    // What the composer does for every coordinator message in this project.
    let status_query = || {
        coordinator::handle_coordinator_chat::<fn(&Task, usize) -> Option<AcpSpawnConfig>>(
            &store, &hub, &runtime, &pid, "/status", None,
        )
        .unwrap();
    };
    let wait = |secs: u64| {
        let sock = sock.clone();
        let id = lead.id.clone();
        tokio::task::spawn_blocking(move || {
            send(
                &sock,
                json!({"cmd":"wait","task_ids":[id],"timeout_secs":secs}),
            )
        })
    };

    let chatter = wait(1);
    while !chatter.is_finished() {
        status_query();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let out = chatter.await.unwrap();
    assert_eq!(out["data"]["timed_out"], true, "{out}");
    assert_eq!(out["data"]["interrupted_by_human"], false, "{out}");

    let addressed = wait(5);
    while !addressed.is_finished() {
        status_query();
        coordinator::append_and_broadcast(
            &store,
            &hub,
            NewEvent {
                task_id: Some(lead.id.clone()),
                project_id: pid.clone(),
                source: EventSource::User,
                kind: EventKind::Message,
                payload: json!({"text":"暂停，先别派 B"}),
            },
        )
        .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let out = addressed.await.unwrap();
    assert_eq!(out["data"]["interrupted_by_human"], true, "{out}");
    assert_eq!(out["data"]["timed_out"], false, "{out}");
    assert_eq!(
        out["data"]["human_input"]["text"], "暂停，先别派 B",
        "{out}"
    );
}

/// A delivered plan item is closed: spawning it again would start a fresh
/// branch from the default base and drop the reviewed commits, so rework goes
/// through steer. A failed attempt may be started over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawn_refuses_to_redispatch_a_delivered_item_but_allows_a_failed_one() {
    let store = Arc::new(EventStore::demo().unwrap());
    let hub = Arc::new(EventHub::new(64));
    let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
    let sock = PathBuf::from(format!("/tmp/kerb-{}.sock", new_id()));
    let _bridge =
        start_lead_bridge(store.clone(), hub.clone(), runtime.clone(), sock.clone()).unwrap();
    let pid = store.list_projects().unwrap().remove(0).id;
    let lead = dispatch(&store, &hub, &runtime, &pid).await;
    assert_eq!(
        send(
            &sock,
            json!({"cmd":"plan","parent_task_id":lead.id,"items":[
                {"title":"A","prompt":"fix","scope_hint":"src"},
                {"title":"B","prompt":"other","scope_hint":"tests"}]})
        )["ok"],
        true
    );
    let plan = pending(&store, &lead.id);
    squad::confirm(&store, &hub, &runtime, &pid, &lead.id, &plan.items).unwrap();
    let spawn = |title: &str| {
        send(
            &sock,
            json!({"cmd":"spawn","parent_task_id":lead.id,"squad_role":"engineer","title":title}),
        )
    };
    let close = |task: &Value, kind: EventKind, source: EventSource| {
        coordinator::append_and_broadcast(
            &store,
            &hub,
            NewEvent {
                task_id: Some(task["data"]["id"].as_str().unwrap().into()),
                project_id: pid.clone(),
                source,
                kind,
                payload: json!({"summary":"closed"}),
            },
        )
        .unwrap();
    };

    let a = spawn("A");
    assert_eq!(a["ok"], true, "{a}");
    let b = spawn("B");
    assert_eq!(b["ok"], true, "{b}");
    close(&b, EventKind::Error, EventSource::Harness);
    close(&a, EventKind::AcceptanceReady, EventSource::Coordinator);

    let again = spawn("A");
    assert_eq!(again["ok"], false, "{again}");
    assert!(
        again["error"].as_str().is_some_and(|e| e.contains("steer")),
        "{again}"
    );
    assert_eq!(store.list_children(&lead.id).unwrap().len(), 2);

    let restarted = spawn("B");
    assert_eq!(restarted["ok"], true, "{restarted}");
    assert_ne!(restarted["data"]["id"], b["data"]["id"]);
}

/// A first stop closes the Lead even from `ready`. A repeated stop writes no
/// second terminal record; it echoes the first one by event id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_stop_writes_the_lead_record_once() {
    let store = Arc::new(EventStore::demo().unwrap());
    let hub = Arc::new(EventHub::new(64));
    let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
    let pid = store.list_projects().unwrap().remove(0).id;
    let lead = dispatch(&store, &hub, &runtime, &pid).await;
    // Park the Lead at `ready` (reviewed, awaiting acceptance), then stop it.
    for (from, to) in [
        ("scouting", "executing"),
        ("executing", "reviewing"),
        ("reviewing", "ready"),
    ] {
        assert!(store.set_squad_phase(&lead.id, from, to).unwrap());
    }
    coordinator::append_and_broadcast(
        &store,
        &hub,
        NewEvent {
            task_id: Some(lead.id.clone()),
            project_id: pid.clone(),
            source: EventSource::Coordinator,
            kind: EventKind::AcceptanceReady,
            payload: json!({"summary":"reviewed"}),
        },
    )
    .unwrap();
    assert_eq!(store.get_task(&lead.id).unwrap().state, TaskState::Done);

    let first = squad::stop(&store, &hub, &runtime, &lead.id).await.unwrap();
    let closed = store.get_task(&lead.id).unwrap();
    assert_eq!(closed.state, TaskState::Failed);
    assert_eq!(closed.squad_phase.as_deref(), Some("stopped"));

    let second = squad::stop(&store, &hub, &runtime, &lead.id).await.unwrap();
    assert_eq!(second.event.event_id, first.event.event_id);
    let events = store.get_task_detail(&lead.id).unwrap().events;
    let written: Vec<_> = events
        .iter()
        .filter(|e| e.payload["stage"] == "小队已停写")
        .collect();
    assert_eq!(written.len(), 1, "{events:?}");
}

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("kerb-team-{}", new_id()));
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn script(&self, name: &str, body: &str) -> String {
        let path = self.0.join(name);
        fs::write(&path, format!("#!/usr/bin/env python3\n{body}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.to_str().unwrap().into()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn exhausted_gate_reports_to_lead_without_attention() {
    let tmp = Temp::new();
    let store = EventStore::open_with_blobs(&tmp.0.join("db"), tmp.0.join("blobs")).unwrap();
    let hub = EventHub::new(32);
    let mut rx = hub.subscribe();
    let path = tmp.0.to_str().unwrap();
    let pid = store.create_project("test", path, "main", "").unwrap().id;
    dna::create_harness_rule(
        &store,
        HarnessRuleCreateInput {
            project_id: pid.clone(),
            kind: "verify_gate".into(),
            pattern: "test -f missing-file".into(),
            value: "1".into(),
            source: Some("manual".into()),
        },
    )
    .unwrap();
    let insert = |role: &str, parent: Option<&str>| {
        store
            .insert_task_row_squad(
                &pid,
                role,
                TaskState::Running,
                "test",
                path,
                "kerb/test",
                "codex",
                None,
                1 << 30,
                60,
                3,
                0,
                parent,
                Some(role),
                None,
                parent.is_none().then_some("executing"),
            )
            .unwrap()
    };
    let lead = insert("lead", None);
    let child = insert("engineer", Some(&lead.id));
    let first =
        verify_gate::complete_turn_or_rework(&store, &hub, &child, &tmp.0, "attempt", 1, 0, None)
            .await
            .unwrap();
    assert!(first.rework_prompt.is_some());
    verify_gate::complete_turn_or_rework(&store, &hub, &child, &tmp.0, "retry", 0, 1, None)
        .await
        .unwrap();
    let detail = store.get_task_detail(&lead.id).unwrap();
    assert!(detail
        .events
        .iter()
        .any(|e| e.payload["verify_gate_report"]["passed"] == false));
    assert_eq!(detail.task.state, TaskState::Running);
    assert_eq!(store.get_task(&child.id).unwrap().state, TaskState::Failed);
    let boot = store.get_bootstrap_state().unwrap();
    assert!(boot.tasks.iter().all(|t| !t.unread_alert));
    assert!(boot.coordinator_events.is_empty());
    while let Ok(env) = rx.try_recv() {
        assert!(env.toast.is_none());
        assert!(!matches!(
            env.event.kind,
            EventKind::DecisionRequired | EventKind::AcceptanceReady
        ));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_socket_relay_and_review_pin_the_complete_patch() {
    let tmp = Temp::new();
    let repo = tmp.0.join("repo");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .current_dir(&repo)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Kerb"]);
    git(&["config", "user.email", "test@kerb.local"]);
    git(&["config", "commit.gpgsign", "false"]);
    git(&["commit", "--allow-empty", "-m", "base"]);
    std::env::set_var("KERB_WORKTREE_ROOT", tmp.0.join("worktrees"));
    let sock = PathBuf::from(format!("/tmp/kerb-{}.sock", new_id()));
    let store =
        Arc::new(EventStore::open_with_blobs(&tmp.0.join("db"), tmp.0.join("blobs")).unwrap());
    let hub = Arc::new(EventHub::new(128));
    let runtime = Arc::new(RuntimeManager::new(store.clone(), hub.clone()));
    let _bridge =
        start_lead_bridge(store.clone(), hub.clone(), runtime.clone(), sock.clone()).unwrap();
    let mut settings = store.get_global_settings();
    settings.default_workspace_mode = "direct".into();
    settings.claude_bin = tmp.script(
        "claude",
        &r#"
import json,os,re,subprocess
os.environ["KERB_CONTROL_SOCK"]="SOCKET_PATH"
def ctl(*args):
    return json.loads(subprocess.check_output(["CTL_PATH",*args]))["data"]
def emit(obj): print(json.dumps(obj),flush=True)
init=json.loads(input())
emit({"type":"control_response","response":{"subtype":"success","request_id":init["request_id"]}})
prompt=json.loads(input())["message"]["content"]
assert "不要改协议" in prompt
if "只读审查" in prompt:
    patch=ctl("diff",re.search(r'diff ([0-9a-f-]{36})',prompt)[1])
    assert len(patch["diff_files"])==2
    result="APPROVE "+patch["head_oid"]
elif "用户确认的工程计划" in prompt:
    parent=re.search(r'--parent ([0-9a-f-]{36})',prompt)[1]
    def run(role,title,*extra):
        t=ctl("spawn","--parent",parent,"--role",role,"--title",title,*extra)
        done=ctl("wait",t["id"],"--timeout","10")["tasks"][0]
        assert done["state"]=="done",done
        return done
    a=run("engineer","A")
    b=run("engineer","B","--base-ref",a["branch_name"])
    assert b["base_ref"]==a["head_oid"]
    assert run("reviewer","Review")["review_approved"]
    result="All reviewed"
else:
    parent=re.search(r'plan ([0-9a-f-]{36})',prompt)[1]
    ctl("plan",parent,json.dumps([{"title":t,"prompt":"Implement "+t} for t in ["A","B"]]))
    result="Plan submitted"
emit({"type":"result","subtype":"success","result":result})
"#
        .replace("SOCKET_PATH", sock.to_str().unwrap())
        .replace("CTL_PATH", env!("CARGO_BIN_EXE_kerb-ctl")),
    );
    settings.codex_bin=tmp.script("codex",r#"
import json,sys,pathlib,subprocess
def emit(**kwargs): print(json.dumps(kwargs),flush=True)
for line in sys.stdin:
    msg=json.loads(line)
    i=msg.get("id")
    if i==1: emit(id=i,result={})
    if i==2: emit(id=i,result={"thread":{"id":"worker"},"approvalPolicy":"untrusted","approvalsReviewer":"user","sandbox":{"type":"workspaceWrite"}})
    if i==3:
        prompt=msg["params"]["input"][0]["text"]
        name="a.txt" if "Implement A" in prompt else "b.txt"
        if name=="b.txt": assert pathlib.Path("a.txt").read_text()=="A delivered\n"
        pathlib.Path(name).write_text(name[0].upper()+" delivered\n")
        subprocess.check_call(["git","add",name])
        subprocess.check_call(["git","commit","-q","-m",name])
        emit(id=i,result={"turn":{"id":"turn"}})
        emit(method="item/completed",params={"threadId":"worker","turnId":"turn","item":{"type":"agentMessage","text":"done"}})
        emit(method="turn/completed",params={"threadId":"worker","turn":{"id":"turn","status":"completed"}})
"#);
    store.save_global_settings(&settings).unwrap();
    let pid = store
        .create_project("repo", repo.to_str().unwrap(), "main", "")
        .unwrap()
        .id;
    let lead = dispatch(&store, &hub, &runtime, &pid).await;
    assert_ne!(Path::new(&lead.worktree_path), repo);
    runtime
        .wait_until_stopped(&lead.id, Duration::from_secs(10), "scouting timeout")
        .await
        .unwrap();
    let plan = pending(&store, &lead.id);
    squad::confirm(&store, &hub, &runtime, &pid, &lead.id, &plan.items).unwrap();
    runtime
        .wait_until_stopped(&lead.id, Duration::from_secs(30), "delivery timeout")
        .await
        .unwrap();
    let detail = store.get_task_detail(&lead.id).unwrap();
    assert_eq!(
        detail.task.squad_phase.as_deref(),
        Some("ready"),
        "{:?} {:?}",
        detail.events,
        store.list_children(&lead.id)
    );
    let accepted = detail
        .events
        .iter()
        .find(|e| e.kind == EventKind::AcceptanceReady)
        .unwrap();
    let patch = send(&sock, json!({"cmd":"diff","task_id":lead.id}));
    assert_eq!(patch["data"]["head_oid"], accepted.payload["head_oid"]);
    for line in ["+A delivered", "+B delivered"] {
        assert!(patch["data"]["diff_files"].to_string().contains(line));
    }
    assert!(!repo.join("a.txt").exists());
}

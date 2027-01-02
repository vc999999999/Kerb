use super::*;

fn squad(store: &EventStore) -> (Task, Task) {
    let project = store
        .create_project("repo", "/tmp/repo", "main", "")
        .unwrap();
    let insert = |role: &str, parent: Option<&str>, phase: Option<&str>| {
        store
            .insert_task_row_squad(
                &project.id,
                role,
                TaskState::Running,
                "running",
                "/tmp/wt",
                "kerb/task",
                "codex",
                None,
                DEFAULT_DISK_LIMIT_BYTES,
                600,
                3,
                0,
                parent,
                Some(role),
                Some("main"),
                phase,
            )
            .unwrap()
    };
    let lead = insert("lead", None, Some("scouting"));
    let child = insert("engineer", Some(&lead.id), None);
    (lead, child)
}

fn event(task: &Task, kind: EventKind, payload: Value) -> NewEvent {
    NewEvent {
        task_id: Some(task.id.clone()),
        project_id: task.project_id.clone(),
        source: EventSource::Harness,
        kind,
        payload,
    }
}

#[test]
fn upgrades_v10_with_backup_and_preserves_legacy_tasks() {
    let dir = std::env::temp_dir().join(new_id());
    let path = dir.join("kerb.db");
    let store = EventStore::open(&path).unwrap();
    let project = store
        .create_project("repo", "/tmp/repo", "main", "")
        .unwrap();
    let legacy = store
        .insert_task_row(
            &project.id,
            "legacy",
            TaskState::Done,
            "done",
            "/tmp/wt",
            "kerb/task",
            DEFAULT_DISK_LIMIT_BYTES,
            0,
        )
        .unwrap();
    store
        .conn()
        .execute_batch(
            "DROP INDEX idx_tasks_parent_task_id;
             ALTER TABLE tasks DROP COLUMN parent_task_id;
             ALTER TABLE tasks DROP COLUMN squad_role;
             ALTER TABLE tasks DROP COLUMN base_ref;
             ALTER TABLE tasks DROP COLUMN squad_phase;
             PRAGMA user_version = 10;",
        )
        .unwrap();
    drop(store);

    let store = EventStore::open(&path).unwrap();
    assert_eq!(store.schema_version().unwrap(), 11);
    let backup = Connection::open(dir.join("kerb.db.bak-v10")).unwrap();
    assert_eq!(
        backup
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        10
    );
    assert_eq!(
        store
            .conn()
            .query_row(
                "SELECT name FROM pragma_index_info('idx_tasks_parent_task_id')",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "parent_task_id"
    );
    let mut old_json = json!(legacy);
    for field in ["parent_task_id", "squad_role", "base_ref", "squad_phase"] {
        old_json.as_object_mut().unwrap().remove(field);
    }
    let old_task: Task = serde_json::from_value(old_json).unwrap();
    assert_eq!(json!(old_task), json!(store.get_task(&legacy.id).unwrap()));
    assert!(old_task.squad_role.is_none() && old_task.squad_phase.is_none());
    assert!(old_task.base_ref.is_none() && old_task.parent_task_id.is_none());
    drop(backup);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn squad_round_trip_and_lead_phase_compare_and_swap() {
    let dir = std::env::temp_dir().join(new_id());
    let path = dir.join("kerb.db");
    let store = EventStore::open(&path).unwrap();
    let (lead, child) = squad(&store);
    assert!(store
        .set_squad_phase(&lead.id, "scouting", "plan_pending")
        .unwrap());
    assert!(!store
        .set_squad_phase(&lead.id, "scouting", "executing")
        .unwrap());
    assert!(!store
        .set_squad_phase(&child.id, "scouting", "executing")
        .unwrap());
    assert!(store
        .set_squad_phase(&lead.id, "plan_pending", "invalid")
        .is_err());
    drop(store);

    let store = EventStore::open(&path).unwrap();
    let children = store.list_children(&lead.id).unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].id, child.id);
    assert_eq!(
        children[0].parent_task_id.as_deref(),
        Some(lead.id.as_str())
    );
    assert_eq!(children[0].squad_role.as_deref(), Some("engineer"));
    assert_eq!(children[0].base_ref.as_deref(), Some("main"));
    for tasks in [
        store.list_tasks_by_project(&lead.project_id).unwrap(),
        store.get_bootstrap_state().unwrap().tasks,
    ] {
        let lead = tasks.iter().find(|t| t.id == lead.id).unwrap();
        assert_eq!(lead.squad_role.as_deref(), Some("lead"));
        assert_eq!(lead.squad_phase.as_deref(), Some("plan_pending"));
    }
    store.soft_delete_task(&child.id).unwrap();
    assert!(store.list_children(&lead.id).unwrap().is_empty());
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_leads_raise_squad_alerts() {
    let store = EventStore::open(Path::new(":memory:")).unwrap();
    let (lead, child) = squad(&store);
    for kind in [EventKind::DecisionRequired, EventKind::Error] {
        for task in [&child, &lead] {
            let (_, updated) = store.append_event(event(task, kind, json!({}))).unwrap();
            assert_eq!(updated.unwrap().unread_alert, task.id == lead.id);
            store.ack_task_alert(&task.id).unwrap();
        }
    }
}

#[test]
fn interrupted_stop_cancels_blocked_tasks_but_preserves_other_decisions() {
    let store = EventStore::open(Path::new(":memory:")).unwrap();
    let (lead, child) = squad(&store);
    let (other, other_child) = squad(&store);
    for task in [&lead, &child, &other, &other_child] {
        store
            .append_event(event(task, EventKind::DecisionRequired, json!({})))
            .unwrap();
    }
    assert!(store
        .set_squad_phase(&lead.id, "scouting", "stopped")
        .unwrap());
    assert_eq!(store.reconcile_interrupted_tasks().unwrap(), 2);
    for task in [lead, child] {
        let fresh = store.get_task(&task.id).unwrap();
        assert_eq!(fresh.state, TaskState::Failed);
        assert!(fresh.blocked_kind.is_none() && !fresh.unread_alert);
    }
    for task in [other, other_child] {
        assert_eq!(store.get_task(&task.id).unwrap().state, TaskState::Blocked);
    }
}

#[test]
fn stopped_squad_rejects_late_transitions_without_persisting_events_or_blobs() {
    let dir = std::env::temp_dir().join(new_id());
    let store = EventStore::open_with_blobs(Path::new(":memory:"), dir.clone()).unwrap();
    let (lead, child) = squad(&store);
    assert!(store
        .set_squad_phase(&lead.id, "scouting", "stopped")
        .unwrap());
    assert!(!store
        .set_squad_phase(&lead.id, "stopped", "executing")
        .unwrap());
    for task in [&lead, &child] {
        for (kind, payload) in [
            (
                EventKind::AcceptanceReady,
                json!({"summary": "x".repeat(80 * 1024)}),
            ),
            (EventKind::StateChanged, json!({"to":"running"})),
            (EventKind::StateChanged, json!({"to":"done"})),
            (EventKind::DecisionRequired, json!({})),
            (EventKind::DecisionResolved, json!({"action_id":"expand"})),
            (EventKind::ReviewCommentsSent, json!({})),
            (EventKind::Error, json!({})),
            (EventKind::CrashRecovered, json!({})),
        ] {
            assert!(matches!(
                store.append_event(event(task, kind, payload)),
                Err(StoreError::SquadStopped)
            ));
        }
        let detail = store.get_task_detail(&task.id).unwrap();
        assert!(detail.events.is_empty());
        assert_eq!(detail.task.state, TaskState::Running);
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    std::fs::remove_dir(dir).unwrap();

    // The process stopped between the phase CAS and the final cancellation.
    assert_eq!(store.reconcile_interrupted_tasks().unwrap(), 2);
    for task in [&lead, &child] {
        assert_eq!(store.get_task(&task.id).unwrap().state, TaskState::Failed);
        store.archive_task(&task.id).unwrap();
        store.soft_delete_task(&task.id).unwrap();
        assert!(store
            .append_event(event(task, EventKind::StateChanged, json!({"to":"failed"})))
            .is_err());
        assert_eq!(store.get_task(&task.id).unwrap().state, TaskState::Deleted);
    }
}

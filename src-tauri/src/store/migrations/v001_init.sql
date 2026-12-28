-- Migration v1: Kerb baseline schema (WAL mode, append-only events)

CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS projects (
    id                       TEXT PRIMARY KEY,
    name                     TEXT NOT NULL,
    repo_path                TEXT NOT NULL,
    default_branch           TEXT NOT NULL DEFAULT 'main',
    coordinator_instructions TEXT NOT NULL DEFAULT '',
    created_at               TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
    id                     TEXT PRIMARY KEY,
    project_id             TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    title                  TEXT NOT NULL,
    state                  TEXT NOT NULL,
    blocked_kind           TEXT,
    stage                  TEXT NOT NULL DEFAULT '',
    worktree_path          TEXT NOT NULL,
    branch_name            TEXT NOT NULL,
    adapter_kind           TEXT NOT NULL DEFAULT 'opencode',
    session_id             TEXT,
    quota_disk_limit_bytes INTEGER NOT NULL,
    quota_timeout_secs     INTEGER NOT NULL,
    quota_max_errors       INTEGER NOT NULL,
    disk_usage_bytes       INTEGER NOT NULL DEFAULT 0,
    unread_alert           INTEGER NOT NULL DEFAULT 0,
    muted                  INTEGER NOT NULL DEFAULT 0,
    created_at             TEXT NOT NULL,
    updated_at             TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_tasks_project_state ON tasks(project_id, state);

CREATE TABLE IF NOT EXISTS events (
    seq          INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id     TEXT NOT NULL UNIQUE,
    task_id      TEXT REFERENCES tasks(id) ON DELETE CASCADE,
    project_id   TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    source       TEXT NOT NULL,
    kind         TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at   TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_task_seq ON events(task_id, seq);
CREATE INDEX IF NOT EXISTS idx_events_project_seq ON events(project_id, seq);

CREATE TABLE IF NOT EXISTS checkpoints (
    id                  TEXT PRIMARY KEY,
    task_id             TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    label               TEXT NOT NULL,
    git_tree_oid        TEXT NOT NULL,
    session_anchor      TEXT,
    changed_files_count INTEGER NOT NULL DEFAULT 0,
    disk_delta_bytes    INTEGER NOT NULL DEFAULT 0,
    created_at          TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_checkpoints_task ON checkpoints(task_id, created_at);

CREATE TABLE IF NOT EXISTS review_comments (
    id          TEXT PRIMARY KEY,
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    file_path   TEXT NOT NULL,
    line_number INTEGER NOT NULL,
    side        TEXT NOT NULL DEFAULT 'new',
    body        TEXT NOT NULL,
    status      TEXT NOT NULL DEFAULT 'draft',
    created_at  TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_review_comments_task ON review_comments(task_id, status);

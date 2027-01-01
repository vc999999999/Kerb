-- Crash-safe execution instances and idempotent batch dispatch.

-- One row per (autopilot, due_at) round. Written before the agent is dispatched, so a
-- crash between dispatch and bookkeeping cannot dispatch the same round twice.
CREATE TABLE IF NOT EXISTS autopilot_runs (
  id TEXT PRIMARY KEY,
  autopilot_id TEXT NOT NULL REFERENCES autopilots(id) ON DELETE CASCADE,
  due_at TEXT NOT NULL,
  task_id TEXT,
  precheck_status TEXT,
  created_at TEXT NOT NULL,
  UNIQUE(autopilot_id, due_at)
);

CREATE INDEX IF NOT EXISTS idx_autopilot_runs_lookup ON autopilot_runs(autopilot_id, due_at);

-- plan_item_id -> task_id, so retrying a partially dispatched plan reuses the tasks that
-- already started instead of dispatching them a second time.
CREATE TABLE IF NOT EXISTS plan_item_dispatches (
  plan_item_id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  task_id TEXT NOT NULL,
  created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS friction_events (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  task_id TEXT,
  kind TEXT NOT NULL,
  adapter_kind TEXT NOT NULL DEFAULT '',
  scope_tag TEXT NOT NULL DEFAULT '',
  fingerprint TEXT NOT NULL,
  detail TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_friction_project_kind_fp
  ON friction_events (project_id, kind, fingerprint);

CREATE INDEX IF NOT EXISTS idx_friction_project_scope
  ON friction_events (project_id, scope_tag, adapter_kind);

CREATE TABLE IF NOT EXISTS harness_rules (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  pattern TEXT NOT NULL,
  value TEXT NOT NULL DEFAULT '',
  enabled INTEGER NOT NULL DEFAULT 1,
  hit_count INTEGER NOT NULL DEFAULT 0,
  last_hit_at TEXT,
  source TEXT NOT NULL DEFAULT 'manual',
  created_at TEXT NOT NULL,
  UNIQUE (project_id, kind, pattern)
);

CREATE INDEX IF NOT EXISTS idx_harness_rules_project_kind
  ON harness_rules (project_id, kind, enabled);

CREATE TABLE IF NOT EXISTS harness_proposals (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  pattern TEXT NOT NULL,
  value TEXT NOT NULL DEFAULT '',
  title TEXT NOT NULL,
  rationale TEXT NOT NULL,
  evidence_count INTEGER NOT NULL DEFAULT 1,
  status TEXT NOT NULL DEFAULT 'pending',
  probe_status TEXT NOT NULL DEFAULT 'none',
  probe_output TEXT NOT NULL DEFAULT '',
  created_at TEXT NOT NULL,
  resolved_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_harness_proposals_project_status
  ON harness_proposals (project_id, status);

CREATE TABLE IF NOT EXISTS agent_route_stats (
  project_id TEXT NOT NULL,
  scope_tag TEXT NOT NULL,
  adapter_kind TEXT NOT NULL,
  merged_count INTEGER NOT NULL DEFAULT 0,
  first_pass_count INTEGER NOT NULL DEFAULT 0,
  rework_count INTEGER NOT NULL DEFAULT 0,
  failed_count INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL,
  PRIMARY KEY (project_id, scope_tag, adapter_kind)
);

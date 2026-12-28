-- Migration v3: Indexes for cold-data compaction and event kind lookups

CREATE INDEX IF NOT EXISTS idx_tasks_state_updated ON tasks(state, updated_at);
CREATE INDEX IF NOT EXISTS idx_events_kind ON events(kind);

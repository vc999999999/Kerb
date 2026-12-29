-- Schema v5: Alma-inspired local personal memory store (SQL/data-first)
-- Zero-dependency SQLite FTS5 + 30-day soft-archive recycle bin

CREATE TABLE IF NOT EXISTS memories (
    id TEXT PRIMARY KEY,
    project_id TEXT,
    category TEXT NOT NULL DEFAULT 'metric',
    durability TEXT NOT NULL DEFAULT 'permanent',
    content TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '[]',
    source TEXT NOT NULL DEFAULT 'manual',
    importance REAL NOT NULL DEFAULT 0.7,
    access_count INTEGER NOT NULL DEFAULT 0,
    source_task_id TEXT,
    origin_time TEXT NOT NULL,
    expires_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS memory_archive (
    id TEXT PRIMARY KEY,
    original_id TEXT NOT NULL,
    project_id TEXT,
    category TEXT NOT NULL,
    durability TEXT NOT NULL,
    content TEXT NOT NULL,
    tags TEXT NOT NULL DEFAULT '[]',
    source TEXT NOT NULL,
    importance REAL NOT NULL,
    access_count INTEGER NOT NULL DEFAULT 0,
    source_task_id TEXT,
    origin_time TEXT NOT NULL,
    original_created_at TEXT NOT NULL,
    original_updated_at TEXT NOT NULL,
    archived_at TEXT NOT NULL,
    archived_reason TEXT NOT NULL,
    merged_into TEXT
);

CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
    memory_id UNINDEXED,
    content,
    tags,
    category,
    tokenize='unicode61'
);

CREATE INDEX IF NOT EXISTS idx_memories_project_cat ON memories(project_id, category);
CREATE INDEX IF NOT EXISTS idx_memories_updated ON memories(updated_at DESC);
CREATE INDEX IF NOT EXISTS idx_memory_archive_at ON memory_archive(archived_at DESC);

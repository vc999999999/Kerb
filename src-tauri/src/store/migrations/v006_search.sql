-- FTS rowids must survive a VACUUM and refer to precisely one active memory.
ALTER TABLE memories RENAME TO memories_v5;
CREATE TABLE IF NOT EXISTS memories (
    search_id INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE,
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


INSERT INTO memories SELECT rowid, * FROM memories_v5;
DROP TABLE memories_v5;
DROP TABLE memories_fts;
CREATE INDEX idx_memory_scope_updated ON memories(project_id, updated_at DESC, id);
CREATE INDEX idx_memory_exact ON memories(project_id, content, durability, category);
CREATE INDEX idx_memory_recent ON memories(updated_at DESC,id);
CREATE INDEX idx_archive_scope ON memory_archive(project_id,archived_at DESC);
CREATE VIRTUAL TABLE memories_fts USING fts5(terms, tokenize='unicode61');
CREATE TRIGGER memories_delete AFTER DELETE ON memories BEGIN
    DELETE FROM memories_fts WHERE rowid=OLD.search_id;
END;
CREATE TABLE project_sql_guards (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    table_name TEXT NOT NULL,
    PRIMARY KEY (project_id,table_name)
);
DELETE FROM permission_grants WHERE scope='once';

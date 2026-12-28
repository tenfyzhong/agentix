CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL CHECK (json_valid(data)),
    root TEXT GENERATED ALWAYS AS (json_extract(data, '$.root')) STORED UNIQUE
);
CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL CHECK (json_valid(data)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(data, '$.project_id')) STORED REFERENCES projects(id)
);
CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL CHECK (json_valid(data)),
    job_id TEXT GENERATED ALWAYS AS (json_extract(data, '$.job_id')) STORED REFERENCES jobs(id)
);
CREATE TABLE IF NOT EXISTS plans (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL CHECK (json_valid(data)),
    task_id TEXT GENERATED ALWAYS AS (json_extract(data, '$.task_id')) STORED REFERENCES tasks(id),
    version INTEGER GENERATED ALWAYS AS (json_extract(data, '$.version')) STORED,
    UNIQUE(task_id, version)
);
CREATE TABLE IF NOT EXISTS task_leases (
    id TEXT PRIMARY KEY REFERENCES tasks(id),
    data TEXT NOT NULL CHECK (json_valid(data)),
    executor_ref TEXT GENERATED ALWAYS AS (json_extract(data, '$.executor_ref')) STORED,
    session_ref TEXT GENERATED ALWAYS AS (json_extract(data, '$.session_ref')) STORED,
    UNIQUE(executor_ref, session_ref)
);
CREATE TABLE IF NOT EXISTS task_dependencies (
    task_id TEXT NOT NULL REFERENCES tasks(id),
    dependency_id TEXT NOT NULL REFERENCES tasks(id),
    PRIMARY KEY(task_id, dependency_id),
    CHECK(task_id != dependency_id)
);
CREATE TABLE IF NOT EXISTS task_events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    job_id TEXT,
    data TEXT NOT NULL CHECK (json_valid(data))
);
CREATE INDEX IF NOT EXISTS events_by_job ON task_events(job_id, sequence);
CREATE INDEX IF NOT EXISTS tasks_by_job ON tasks(job_id);
CREATE INDEX IF NOT EXISTS jobs_by_project ON jobs(project_id);
CREATE TABLE IF NOT EXISTS milestones (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL CHECK (json_valid(data)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(data, '$.project_id')) STORED REFERENCES projects(id)
);
CREATE TABLE IF NOT EXISTS issues (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL CHECK (json_valid(data)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(data, '$.project_id')) STORED REFERENCES projects(id)
);
CREATE INDEX IF NOT EXISTS issues_by_project_status ON issues(project_id, json_extract(data, '$.status'), id);
CREATE INDEX IF NOT EXISTS issues_by_milestone ON issues(json_extract(data, '$.milestone_id'), id);
CREATE INDEX IF NOT EXISTS milestones_by_project_order ON milestones(project_id, json_extract(data, '$.order'), id);
CREATE INDEX IF NOT EXISTS jobs_by_issue ON jobs(json_extract(data, '$.issue_id'), id);
CREATE INDEX IF NOT EXISTS jobs_by_parent ON jobs(json_extract(data, '$.parent_job_id'), id);
CREATE TABLE IF NOT EXISTS idempotency_keys (
    key TEXT PRIMARY KEY,
    fingerprint TEXT NOT NULL,
    result TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS projection_state (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS document_deletions (
    id TEXT PRIMARY KEY,
    data TEXT NOT NULL CHECK (json_valid(data))
);
CREATE INDEX IF NOT EXISTS projects_by_name ON projects(json_extract(data, '$.name'));
CREATE INDEX IF NOT EXISTS tasks_by_project ON tasks(json_extract(data, '$.project_id'));
CREATE INDEX IF NOT EXISTS tasks_by_project_activity ON tasks(json_extract(data, '$.project_id'), json_extract(data, '$.updated_at'));
CREATE INDEX IF NOT EXISTS jobs_by_project_activity ON jobs(project_id, json_extract(data, '$.updated_at'));
CREATE INDEX IF NOT EXISTS tasks_by_job_status ON tasks(job_id, json_extract(data, '$.status'), id);
CREATE INDEX IF NOT EXISTS tasks_by_project_name ON tasks(json_extract(data, '$.project_id'), id, json_extract(data, '$.name'));
CREATE INDEX IF NOT EXISTS jobs_by_project_name ON jobs(project_id, id, json_extract(data, '$.name'));
CREATE INDEX IF NOT EXISTS tasks_by_project_day_sequence ON tasks(json_extract(data, '$.project_id'), CAST(json_extract(data, '$.created_at')/86400 AS INTEGER), json_extract(data, '$.sequence'));
CREATE INDEX IF NOT EXISTS jobs_by_project_day_sequence ON jobs(project_id, CAST(json_extract(data, '$.created_at')/86400 AS INTEGER), json_extract(data, '$.sequence'));
CREATE INDEX IF NOT EXISTS tasks_by_session ON tasks(json_extract(data, '$.last_session'));
CREATE INDEX IF NOT EXISTS tasks_by_session_job_activity ON tasks(json_extract(data, '$.last_session'), job_id, json_extract(data, '$.updated_at'));
CREATE INDEX IF NOT EXISTS tasks_by_job_session_activity ON tasks(job_id, json_extract(data, '$.updated_at')) WHERE json_extract(data, '$.last_session') IS NOT NULL;
CREATE INDEX IF NOT EXISTS leases_by_session ON task_leases(session_ref);
CREATE INDEX IF NOT EXISTS jobs_by_session ON jobs(json_extract(data, '$.session_id'));
CREATE INDEX IF NOT EXISTS leases_by_expiry ON task_leases(json_extract(data, '$.lease_expires_at'));
CREATE INDEX IF NOT EXISTS dependencies_by_dependency ON task_dependencies(dependency_id, task_id);
CREATE INDEX IF NOT EXISTS events_by_project ON task_events(json_extract(data, '$.project_id'), sequence);
CREATE TABLE IF NOT EXISTS document_registry (
    key TEXT PRIMARY KEY,
    path TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS documents_by_path ON document_registry(path);
CREATE TABLE IF NOT EXISTS pending_documents (
    key TEXT PRIMARY KEY,
    generation TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS discussion_sessions (
    session_id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    activity INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS discussion_turns (
    position INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id TEXT NOT NULL REFERENCES discussion_sessions(session_id),
    turn_id TEXT NOT NULL,
    source TEXT NOT NULL,
    messages TEXT NOT NULL CHECK(json_valid(messages)),
    job_id TEXT,
    UNIQUE(session_id, turn_id)
);
CREATE INDEX IF NOT EXISTS discussion_pending ON discussion_turns(session_id, job_id, position);
CREATE INDEX IF NOT EXISTS discussion_job ON discussion_turns(job_id) WHERE job_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS discussion_activity ON discussion_sessions(activity);
CREATE TABLE IF NOT EXISTS discussion_parents (
    position INTEGER PRIMARY KEY REFERENCES discussion_turns(position) ON DELETE CASCADE,
    job_id TEXT NOT NULL REFERENCES jobs(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS discussion_parents_by_job ON discussion_parents(job_id);
CREATE TABLE IF NOT EXISTS memory_pending_turns (
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    PRIMARY KEY(session_id, turn_id),
    FOREIGN KEY(session_id, turn_id) REFERENCES discussion_turns(session_id, turn_id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS memory_pending_by_project ON memory_pending_turns(project_id);
-- Preserve ownership of receipts published before their turn was attached to a Job.
CREATE TABLE IF NOT EXISTS memory_source_job_bindings (
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    job_id TEXT NOT NULL,
    PRIMARY KEY(session_id, turn_id)
);
CREATE INDEX IF NOT EXISTS memory_source_bindings_by_job ON memory_source_job_bindings(job_id);
CREATE TABLE IF NOT EXISTS project_lookup (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    canonical_root TEXT NOT NULL,
    folded_key TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS project_lookup_by_root ON project_lookup(canonical_root);
CREATE INDEX IF NOT EXISTS project_lookup_by_key ON project_lookup(folded_key);
CREATE TABLE IF NOT EXISTS memory_source_identity (
    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
    instance_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS memory_source_heads (
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    project_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    content_hash TEXT NOT NULL,
    PRIMARY KEY(session_id,turn_id)
);
CREATE TABLE IF NOT EXISTS memory_source_outbox (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    receipt_id TEXT NOT NULL UNIQUE,
    project_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    snapshot TEXT NOT NULL CHECK(json_valid(snapshot)),
    acknowledged INTEGER NOT NULL DEFAULT 0 CHECK(acknowledged IN (0,1)),
    UNIQUE(session_id,turn_id,revision)
);
CREATE INDEX IF NOT EXISTS memory_source_pending ON memory_source_outbox(sequence) WHERE acknowledged=0;
CREATE INDEX IF NOT EXISTS memory_source_project ON memory_source_outbox(project_id,sequence);
CREATE TABLE IF NOT EXISTS event_watermarks (
    scope TEXT PRIMARY KEY,
    sequence INTEGER NOT NULL CHECK(sequence >= 0)
);
CREATE INDEX IF NOT EXISTS events_by_age ON task_events(json_extract(data,'$.occurred_at'),sequence);
CREATE TABLE IF NOT EXISTS event_retention (
    id INTEGER PRIMARY KEY CHECK(id=1),
    enabled INTEGER NOT NULL DEFAULT 1,
    retain_days INTEGER NOT NULL DEFAULT 30,
    interval_seconds INTEGER NOT NULL DEFAULT 86400,
    next_run_at INTEGER NOT NULL DEFAULT 0,
    compact_after INTEGER NOT NULL DEFAULT 0,
    compact_through INTEGER NOT NULL DEFAULT 0,
    pruned_through INTEGER NOT NULL DEFAULT 0,
    runs INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO event_retention(id,compact_through)
    VALUES (1,COALESCE((SELECT MAX(sequence) FROM task_events),0));
CREATE TRIGGER IF NOT EXISTS event_watermark_insert AFTER INSERT ON task_events BEGIN
    INSERT INTO event_watermarks(scope,sequence) VALUES ('',NEW.sequence)
        ON CONFLICT(scope) DO UPDATE SET sequence=MAX(sequence,excluded.sequence);
    INSERT INTO event_watermarks(scope,sequence)
        SELECT json_extract(NEW.data,'$.project_id'),NEW.sequence
        WHERE json_extract(NEW.data,'$.project_id') IS NOT NULL
        ON CONFLICT(scope) DO UPDATE SET sequence=MAX(sequence,excluded.sequence);
END;
-- Protect relative locations from older processes holding open connections.

CREATE TRIGGER IF NOT EXISTS relative_projects_insert BEFORE INSERT ON projects
WHEN (SELECT user_version FROM pragma_user_version) >= 19
    AND (substr(json_extract(NEW.data, '$.document_directory'), 1, 1) IN ('/', '\')
        OR json_extract(NEW.data, '$.document_directory') GLOB '[A-Za-z]:*')
BEGIN
    SELECT RAISE(ABORT, 'relative document path required');
END;

CREATE TRIGGER IF NOT EXISTS relative_projects_update BEFORE UPDATE ON projects
WHEN (SELECT user_version FROM pragma_user_version) >= 19
    AND (substr(json_extract(NEW.data, '$.document_directory'), 1, 1) IN ('/', '\')
        OR json_extract(NEW.data, '$.document_directory') GLOB '[A-Za-z]:*')
BEGIN
    SELECT RAISE(ABORT, 'relative document path required');
END;

CREATE TRIGGER IF NOT EXISTS relative_jobs_insert BEFORE INSERT ON jobs
WHEN (SELECT user_version FROM pragma_user_version) >= 19
    AND (substr(json_extract(NEW.data, '$.document_path'), 1, 1) IN ('/', '\')
        OR json_extract(NEW.data, '$.document_path') GLOB '[A-Za-z]:*')
BEGIN
    SELECT RAISE(ABORT, 'relative document path required');
END;

CREATE TRIGGER IF NOT EXISTS relative_jobs_update BEFORE UPDATE ON jobs
WHEN (SELECT user_version FROM pragma_user_version) >= 19
    AND (substr(json_extract(NEW.data, '$.document_path'), 1, 1) IN ('/', '\')
        OR json_extract(NEW.data, '$.document_path') GLOB '[A-Za-z]:*')
BEGIN
    SELECT RAISE(ABORT, 'relative document path required');
END;

CREATE TRIGGER IF NOT EXISTS relative_plans_insert BEFORE INSERT ON plans
WHEN (SELECT user_version FROM pragma_user_version) >= 19
    AND (substr(json_extract(NEW.data, '$.path'), 1, 1) IN ('/', '\')
        OR json_extract(NEW.data, '$.path') GLOB '[A-Za-z]:*')
BEGIN
    SELECT RAISE(ABORT, 'relative document path required');
END;

CREATE TRIGGER IF NOT EXISTS relative_plans_update BEFORE UPDATE ON plans
WHEN (SELECT user_version FROM pragma_user_version) >= 19
    AND (substr(json_extract(NEW.data, '$.path'), 1, 1) IN ('/', '\')
        OR json_extract(NEW.data, '$.path') GLOB '[A-Za-z]:*')
BEGIN
    SELECT RAISE(ABORT, 'relative document path required');
END;

CREATE TRIGGER IF NOT EXISTS relative_document_registry_insert BEFORE INSERT ON document_registry
WHEN (SELECT user_version FROM pragma_user_version) >= 19
    AND (substr(NEW.path, 1, 1) IN ('/', '\')
        OR NEW.path GLOB '[A-Za-z]:*')
BEGIN
    SELECT RAISE(ABORT, 'relative document path required');
END;

CREATE TRIGGER IF NOT EXISTS relative_document_registry_update BEFORE UPDATE ON document_registry
WHEN (SELECT user_version FROM pragma_user_version) >= 19
    AND (substr(NEW.path, 1, 1) IN ('/', '\')
        OR NEW.path GLOB '[A-Za-z]:*')
BEGIN
    SELECT RAISE(ABORT, 'relative document path required');
END;
-- Durable cancellation history is independent of event retention and Job reopening.
CREATE TABLE IF NOT EXISTS memory_job_cancellations (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    project_id TEXT NOT NULL,
    job_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    cancelled_at INTEGER NOT NULL,
    UNIQUE(job_id, revision)
);
CREATE INDEX IF NOT EXISTS memory_cancelled_job ON memory_job_cancellations(job_id);
CREATE TRIGGER IF NOT EXISTS memory_job_cancelled AFTER UPDATE OF data ON jobs
WHEN json_extract(new.data,'$.status')='CANCELLED'
 AND json_extract(old.data,'$.status') IS NOT 'CANCELLED'
BEGIN
    INSERT OR IGNORE INTO memory_job_cancellations(project_id,job_id,revision,cancelled_at)
    VALUES(json_extract(new.data,'$.project_id'),new.id,json_extract(new.data,'$.revision'),coalesce(json_extract(new.data,'$.cancelled_at'),json_extract(new.data,'$.updated_at')));
END;
CREATE INDEX IF NOT EXISTS issues_with_legacy_content ON issues(id) WHERE json_type(data,'$.requirement') IS NOT NULL OR json_type(data,'$.acceptance') IS NOT NULL OR json_type(data,'$.notes') IS NOT NULL;
CREATE TRIGGER IF NOT EXISTS issue_metadata_insert BEFORE INSERT ON issues
WHEN json_type(NEW.data,'$.requirement') IS NOT NULL OR json_type(NEW.data,'$.acceptance') IS NOT NULL OR json_type(NEW.data,'$.notes') IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'Issue content belongs in Obsidian; upgrade the client'); END;
CREATE TRIGGER IF NOT EXISTS issue_metadata_update BEFORE UPDATE OF data ON issues
WHEN json_type(NEW.data,'$.requirement') IS NOT NULL OR json_type(NEW.data,'$.acceptance') IS NOT NULL OR json_type(NEW.data,'$.notes') IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'Issue content belongs in Obsidian; upgrade the client'); END;
-- Older connected writers must not drop or corrupt Milestone lifecycle metadata.
CREATE TRIGGER IF NOT EXISTS milestone_status_insert BEFORE INSERT ON milestones
WHEN json_type(NEW.data, '$.status') IS NOT 'text'
    OR json_extract(NEW.data, '$.status') NOT IN ('PLANNED', 'ACTIVE', 'COMPLETED', 'CANCELLED')
BEGIN
    SELECT RAISE(ABORT, 'invalid Milestone status; upgrade Agentix and Taskix together');
END;
CREATE TRIGGER IF NOT EXISTS milestone_status_update BEFORE UPDATE OF data ON milestones
WHEN json_type(NEW.data, '$.status') IS NOT 'text'
    OR json_extract(NEW.data, '$.status') NOT IN ('PLANNED', 'ACTIVE', 'COMPLETED', 'CANCELLED')
BEGIN
    SELECT RAISE(ABORT, 'invalid Milestone status; upgrade Agentix and Taskix together');
END;

-- Reject older connected writers that would silently erase a classification.
CREATE TRIGGER IF NOT EXISTS issue_type_update BEFORE UPDATE OF data ON issues
WHEN (json_type(OLD.data, '$.issue_type') IS NOT NULL AND json_type(NEW.data, '$.issue_type') IS NULL)
    OR (json_type(NEW.data, '$.issue_type') IS NOT NULL AND json_type(NEW.data, '$.issue_type') IS NOT 'null'
        AND (json_type(NEW.data, '$.issue_type') IS NOT 'text'
            OR json_extract(NEW.data, '$.issue_type') NOT IN ('feature', 'bug', 'enhancement', 'documentation', 'question', 'refactor')))
BEGIN
    SELECT RAISE(ABORT, 'invalid Issue type; upgrade Agentix and Taskix together');
END;
CREATE TRIGGER IF NOT EXISTS issue_type_insert BEFORE INSERT ON issues
WHEN json_type(NEW.data, '$.issue_type') IS NOT NULL AND json_type(NEW.data, '$.issue_type') IS NOT 'null'
    AND (json_type(NEW.data, '$.issue_type') IS NOT 'text'
        OR json_extract(NEW.data, '$.issue_type') NOT IN ('feature', 'bug', 'enhancement', 'documentation', 'question', 'refactor'))
BEGIN
    SELECT RAISE(ABORT, 'invalid Issue type; upgrade Agentix and Taskix together');
END;

PRAGMA user_version = 29;
PRAGMA application_id = 0x4158544b;
CREATE INDEX IF NOT EXISTS jobs_by_followup_session ON jobs(json_extract(data, '$.followup_session_id'));

CREATE INDEX IF NOT EXISTS memory_sources_by_job ON memory_source_outbox(json_extract(snapshot,'$.job_id'),sequence);
CREATE INDEX IF NOT EXISTS memory_sources_by_turn ON memory_source_outbox(session_id,turn_id);

CREATE INDEX IF NOT EXISTS projects_by_remote ON projects(json_extract(data, '$.remote'));

CREATE TABLE IF NOT EXISTS project_merges (
    source TEXT PRIMARY KEY,
    target TEXT NOT NULL,
    CHECK(source<>target)
);

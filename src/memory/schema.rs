pub const SCHEMA_VERSION: i64 = 19;

pub const SPEAKER_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS speakers (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS speaker_fingerprints (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    speaker_id  INTEGER NOT NULL,
    model       TEXT NOT NULL,
    vector      BLOB NOT NULL,
    recorded_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_speaker_fingerprints_speaker
    ON speaker_fingerprints(speaker_id);
"#;

pub const KB_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS kb_scopes (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    description TEXT NOT NULL,
    path        TEXT NOT NULL,
    depth       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS kb_scope_parents (
    scope_id  TEXT NOT NULL,
    parent_id TEXT NOT NULL,
    PRIMARY KEY (scope_id, parent_id)
);

CREATE TABLE IF NOT EXISTS kb_entries (
    id          TEXT PRIMARY KEY,
    kind        TEXT NOT NULL,
    title       TEXT NOT NULL,
    provenance  TEXT NOT NULL,
    created     TEXT NOT NULL,
    updated     TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS kb_entry_scopes (
    entry_id TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    PRIMARY KEY (entry_id, scope_id)
);

CREATE INDEX IF NOT EXISTS idx_kb_entry_scopes_scope ON kb_entry_scopes(scope_id);

CREATE TABLE IF NOT EXISTS kb_usage (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    entry_id   TEXT NOT NULL,
    scope_id   TEXT NOT NULL,
    outcome    TEXT NOT NULL CHECK (outcome IN ('helped', 'did-not-fit', 'user-rejected')),
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_kb_usage_entry ON kb_usage(entry_id, scope_id);

CREATE TABLE IF NOT EXISTS kb_vectors (
    kind   TEXT NOT NULL,
    id     TEXT NOT NULL,
    tag    TEXT NOT NULL,
    vector BLOB NOT NULL,
    PRIMARY KEY (kind, id)
);

CREATE TABLE IF NOT EXISTS kb_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS kb_fts USING fts5(
    entry_id UNINDEXED,
    content,
    tokenize='unicode61 remove_diacritics 2'
);
"#;

pub const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS sessions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at TEXT NOT NULL,
    ended_at   TEXT,
    interface  TEXT NOT NULL,
    title      TEXT,
    summary    TEXT,
    keywords   TEXT
);

CREATE TABLE IF NOT EXISTS session_summary_versions (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id INTEGER NOT NULL,
    title      TEXT,
    summary    TEXT,
    keywords   TEXT,
    replaced_at TEXT NOT NULL,
    replaced_by TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_summary_versions ON session_summary_versions(session_id, id);

CREATE TABLE IF NOT EXISTS session_kb (
    session_id  INTEGER NOT NULL,
    scope_id    TEXT NOT NULL,
    attached_at TEXT NOT NULL,
    PRIMARY KEY (session_id, scope_id)
);

CREATE TABLE IF NOT EXISTS running_summaries (
    scope      TEXT NOT NULL,
    key        TEXT NOT NULL,
    summary    TEXT NOT NULL,
    upto_id    INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (scope, key)
);

CREATE TABLE IF NOT EXISTS messages (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id     INTEGER NOT NULL REFERENCES sessions(id),
    task_id        TEXT,
    parent_task_id TEXT,
    role           TEXT NOT NULL,
    content        TEXT NOT NULL,
    raw_json       TEXT,
    level          TEXT,
    level_change   TEXT,
    created_at     TEXT NOT NULL,
    hidden         INTEGER NOT NULL DEFAULT 0,
    kind           TEXT,
    label          TEXT
);

CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, id);
CREATE INDEX IF NOT EXISTS idx_messages_task    ON messages(task_id);

CREATE TABLE IF NOT EXISTS facts (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    owner      TEXT NOT NULL DEFAULT 'me',
    scope      TEXT NOT NULL DEFAULT 'global',
    scope_ref  TEXT NOT NULL DEFAULT '',
    pinned     INTEGER NOT NULL DEFAULT 0,
    subject    TEXT NOT NULL,
    key        TEXT NOT NULL,
    value      TEXT NOT NULL,
    vector     BLOB,
    vector_tag TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(owner, scope, scope_ref, subject, key, value)
);

CREATE INDEX IF NOT EXISTS idx_facts_subject ON facts(subject);
CREATE INDEX IF NOT EXISTS idx_facts_identity
    ON facts(owner, scope, scope_ref, subject, key);

CREATE TABLE IF NOT EXISTS jobs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    name        TEXT NOT NULL,
    task        TEXT NOT NULL,
    schedule    TEXT NOT NULL,
    grant_json  TEXT NOT NULL,
    state       TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    next_run    TEXT,
    last_run    TEXT,
    last_result TEXT,
    runs        INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_jobs_due ON jobs(state, next_run);

CREATE TABLE IF NOT EXISTS agent_groups (
    id         TEXT PRIMARY KEY,
    goal       TEXT NOT NULL,
    budget     INTEGER NOT NULL,
    spent      INTEGER NOT NULL DEFAULT 0,
    state      TEXT NOT NULL,
    created_at TEXT NOT NULL,
    creator    TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS board (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id   TEXT NOT NULL,
    author     TEXT NOT NULL,
    addressee  TEXT NOT NULL,
    kind       TEXT NOT NULL,
    body       TEXT NOT NULL,
    state      TEXT NOT NULL,
    created_at TEXT NOT NULL,
    owner      TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_board_group ON board(group_id, id);

CREATE TABLE IF NOT EXISTS board_cursors (
    agent_id TEXT NOT NULL,
    group_id TEXT NOT NULL,
    last_id  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (agent_id, group_id)
);

CREATE TABLE IF NOT EXISTS agent_questions (
    id          TEXT PRIMARY KEY,
    from_agent  TEXT NOT NULL,
    to_agent    TEXT NOT NULL,
    text        TEXT NOT NULL,
    answer      TEXT,
    state       TEXT NOT NULL,
    created_at  TEXT NOT NULL,
    settled_at  TEXT
);

CREATE INDEX IF NOT EXISTS idx_questions_to ON agent_questions(to_agent, state);
CREATE INDEX IF NOT EXISTS idx_questions_from ON agent_questions(from_agent);

CREATE TABLE IF NOT EXISTS token_usage (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id  INTEGER NOT NULL,
    task_id     TEXT,
    agent_id    TEXT NOT NULL DEFAULT '',
    role        TEXT NOT NULL DEFAULT '',
    model       TEXT NOT NULL,
    protocol    TEXT NOT NULL,
    counted_in  INTEGER NOT NULL,
    counted_out INTEGER NOT NULL,
    cache_read  INTEGER,
    cache_write INTEGER,
    guessed_in  INTEGER NOT NULL,
    reported    INTEGER NOT NULL DEFAULT 1,
    c_prompt    INTEGER NOT NULL DEFAULT 0,
    c_skills    INTEGER NOT NULL DEFAULT 0,
    c_context   INTEGER NOT NULL DEFAULT 0,
    c_other     INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_usage_session ON token_usage(session_id, id);

CREATE TABLE IF NOT EXISTS grant_audit (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    asked_by   TEXT NOT NULL,
    wanted     TEXT NOT NULL,
    why        TEXT NOT NULL,
    verdict    TEXT NOT NULL,
    decided_by TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS agents (
    agent_id      TEXT PRIMARY KEY,
    kind          TEXT NOT NULL,
    role          TEXT,
    parent_id     TEXT,
    group_id      TEXT,
    task_id       TEXT NOT NULL,
    task          TEXT NOT NULL,
    depth         INTEGER NOT NULL DEFAULT 0,
    iteration     INTEGER NOT NULL DEFAULT 0,
    status        TEXT NOT NULL,
    doing         TEXT NOT NULL DEFAULT '',
    task_json     TEXT,
    status_cursor INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL,
    ended_at      TEXT
);

CREATE INDEX IF NOT EXISTS idx_agents_parent ON agents(parent_id);
CREATE INDEX IF NOT EXISTS idx_agents_status ON agents(status);

CREATE TABLE IF NOT EXISTS agent_mail (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    to_agent     TEXT NOT NULL,
    from_agent   TEXT NOT NULL,
    kind         TEXT NOT NULL,
    priority     TEXT NOT NULL,
    text         TEXT NOT NULL,
    extra        TEXT,
    created_at   TEXT NOT NULL,
    delivered_at TEXT
);

CREATE INDEX IF NOT EXISTS idx_mail_waiting ON agent_mail(to_agent, delivered_at);

CREATE TABLE IF NOT EXISTS agent_events (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    agent_id   TEXT NOT NULL,
    kind       TEXT NOT NULL,
    text       TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_events_agent ON agent_events(agent_id, id);

CREATE TABLE IF NOT EXISTS agent_notes (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    target     TEXT NOT NULL,
    text       TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_notes_target ON agent_notes(target, id);

CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(
    content,
    tokenize='unicode61 remove_diacritics 2'
);

CREATE VIRTUAL TABLE IF NOT EXISTS sessions_fts USING fts5(
    content,
    tokenize='unicode61 remove_diacritics 2'
);
"#;

pub const DROP_LEGACY_INDEX: &str = r#"
DROP TRIGGER IF EXISTS messages_ai;
DROP TABLE IF EXISTS messages_fts;
"#;

pub const REBUILD_FACTS: &str = r#"
CREATE TABLE facts_v7 (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    owner      TEXT NOT NULL DEFAULT 'me',
    scope      TEXT NOT NULL DEFAULT 'global',
    scope_ref  TEXT NOT NULL DEFAULT '',
    pinned     INTEGER NOT NULL DEFAULT 0,
    subject    TEXT NOT NULL,
    key        TEXT NOT NULL,
    value      TEXT NOT NULL,
    vector     BLOB,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(owner, scope, scope_ref, subject, key, value)
);

INSERT INTO facts_v7 (owner, scope, scope_ref, pinned, subject, key, value, created_at, updated_at)
SELECT 'me', 'global', '', 0, subject, key, value, created_at, updated_at FROM facts;

DROP TABLE facts;
ALTER TABLE facts_v7 RENAME TO facts;

CREATE INDEX IF NOT EXISTS idx_facts_subject ON facts(subject);
CREATE INDEX IF NOT EXISTS idx_facts_identity
    ON facts(owner, scope, scope_ref, subject, key);
"#;

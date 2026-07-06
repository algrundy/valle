pub const GEN_PLUMBS: &str = r#"
    CREATE TABLE IF NOT EXISTS acquisition_queue (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    provider TEXT NOT NULL,
    dataset TEXT NOT NULL,
    target_type TEXT NOT NULL,     -- cik_submission, cik_company_facts, filing_doc
    target_key TEXT NOT NULL,      -- CIK0000320193, accession, etc.
    url TEXT NOT NULL,

    status TEXT NOT NULL DEFAULT 'pending',
    priority INTEGER NOT NULL DEFAULT 100,

    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,

    discovered_at TEXT NOT NULL,
    next_attempt_at TEXT,
    started_at TEXT,
    completed_at TEXT,
    last_error TEXT,

    output_path TEXT,
    sha256 TEXT,
    bytes INTEGER,

    UNIQUE(provider, dataset, target_type, target_key)
);


CREATE INDEX IF NOT EXISTS idx_queue_status_priority ON acquisition_queue(status, priority, id);
CREATE INDEX IF NOT EXISTS idx_queue_next_attempt ON acquisition_queue(status, next_attempt_at);

"#;

pub const GEN_TARGET_TABLE: &str = r#"
    CREATE TABLE IF NOT EXISTS target_pages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,

    url TEXT NOT NULL,
    normalized_url TEXT NOT NULL,

    source TEXT NOT NULL DEFAULT 'scheduled',
    priority INTEGER NOT NULL DEFAULT 100,

    status TEXT NOT NULL DEFAULT 'queued',
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,

    max_resources INTEGER NOT NULL DEFAULT 50,

    created_at TEXT NOT NULL,
    available_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,

    last_error TEXT
);

CREATE INDEX IF NOT EXISTS idx_target_pages_next
ON target_pages(status, priority DESC, available_at ASC, created_at ASC);
"#;

pub const GEN_RES_TABLE: &str = r#"

CREATE TABLE IF NOT EXISTS resources (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    page_id TEXT NOT NULL,

    url TEXT NOT NULL,
    normalized_url TEXT NOT NULL,

    resource_type TEXT,
    relationship_type TEXT NOT NULL,

    priority INTEGER NOT NULL DEFAULT 10,

    status TEXT NOT NULL DEFAULT 'queued',
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 2,

    created_at TEXT NOT NULL,
    available_at TEXT NOT NULL,
    started_at TEXT,
    finished_at TEXT,

    last_error TEXT,

    FOREIGN KEY(page_id) REFERENCES target_pages(id),
    UNIQUE(session_id, page_id, normalized_url)
);
CREATE INDEX IF NOT EXISTS idx_resources_next
ON resources(status, priority DESC, available_at ASC, created_at ASC);
"#;

pub const GEN_CAPTURE_RELS: &str = r#"

CREATE TABLE IF NOT EXISTS capture_relationships (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    page_id TEXT NOT NULL,

    parent_url TEXT NOT NULL,
    child_url TEXT NOT NULL,

    relationship_type TEXT NOT NULL,
    resource_type TEXT,

    created_at TEXT NOT NULL,

    FOREIGN KEY(page_id) REFERENCES target_pages(id),
    UNIQUE(session_id, page_id, parent_url, child_url, relationship_type)
);

"#;

pub const GEN_CHUNK_TABLE: &str = r#"

CREATE TABLE IF NOT EXISTS flow_chunks (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    flow_id TEXT NOT NULL,
    side TEXT NOT NULL,

    chunk_index INTEGER NOT NULL,
    offset INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL,

    object_key TEXT NOT NULL,
    sha256 TEXT,

    created_at TEXT NOT NULL,

    UNIQUE(session_id, flow_id, side, chunk_index)
);

"#;

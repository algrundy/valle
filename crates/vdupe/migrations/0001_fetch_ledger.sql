-- No automatic expiry: pruning a claim permits another fetch of the same data.
CREATE TABLE vdupe_fetches (
    fetch_key TEXT PRIMARY KEY CHECK (length(fetch_key) = 64),
    namespace TEXT NOT NULL,
    request JSONB NOT NULL,
    work_subject TEXT NOT NULL,
    work JSONB NOT NULL,
    job_id TEXT NOT NULL UNIQUE,
    generation BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at TIMESTAMPTZ,
    result JSONB
);
CREATE INDEX vdupe_fetch_namespace ON vdupe_fetches(namespace);
CREATE TABLE vdupe_outbox (
    fetch_key TEXT PRIMARY KEY REFERENCES vdupe_fetches(fetch_key),
    job_id TEXT NOT NULL UNIQUE,
    subject TEXT NOT NULL,
    envelope JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    published_at TIMESTAMPTZ
);
CREATE INDEX vdupe_outbox_pending ON vdupe_outbox(created_at, fetch_key)
    WHERE published_at IS NULL;

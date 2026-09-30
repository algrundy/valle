-- Page fetches are keyed by observation (target + request + observation/window
-- key), never by URL alone: the same URL in a later window is new work.
-- Stores identity and dispatch state only. Response bodies live in vproxy's
-- staged objects and vnet's WARC output; `receipt` is vnet's small reference.
CREATE TABLE vdupe_page_fetches (
    fetch_key TEXT PRIMARY KEY CHECK (length(fetch_key) = 64),
    namespace TEXT NOT NULL,
    capture_id TEXT NOT NULL UNIQUE CHECK (length(capture_id) = 64),
    producer_id TEXT NOT NULL,
    observation_key TEXT NOT NULL,
    job JSONB NOT NULL,
    job_id TEXT NOT NULL UNIQUE,
    generation BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    completed_at TIMESTAMPTZ,
    receipt JSONB,
    failed_at TIMESTAMPTZ,
    failure JSONB
);
CREATE INDEX vdupe_page_namespace ON vdupe_page_fetches(namespace, observation_key);
CREATE TABLE vdupe_page_outbox (
    fetch_key TEXT PRIMARY KEY REFERENCES vdupe_page_fetches(fetch_key),
    job_id TEXT NOT NULL UNIQUE,
    subject TEXT NOT NULL,
    envelope JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    published_at TIMESTAMPTZ
);
CREATE INDEX vdupe_page_outbox_pending ON vdupe_page_outbox(created_at, fetch_key)
    WHERE published_at IS NULL;

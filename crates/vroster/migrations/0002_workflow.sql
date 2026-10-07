-- One receipt fences conflicting replays; one outbox row per route/output
-- makes fan-out replay-safe even when publish succeeds before the DB update.
CREATE TABLE vroster_workflow_receipts (
    deployment_id TEXT NOT NULL,
    source_job_id TEXT NOT NULL,
    result_digest TEXT NOT NULL,
    result JSONB NOT NULL,
    received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (deployment_id, source_job_id)
);

CREATE TABLE vroster_workflow_outbox (
    dispatch_id TEXT PRIMARY KEY,
    deployment_id TEXT NOT NULL,
    source_job_id TEXT NOT NULL,
    route_id TEXT NOT NULL,
    output_index INTEGER NOT NULL,
    subject TEXT NOT NULL,
    envelope JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    published_at TIMESTAMPTZ,
    FOREIGN KEY (deployment_id, source_job_id)
        REFERENCES vroster_workflow_receipts (deployment_id, source_job_id)
);

CREATE INDEX vroster_workflow_outbox_pending
    ON vroster_workflow_outbox (created_at, dispatch_id)
    WHERE published_at IS NULL;

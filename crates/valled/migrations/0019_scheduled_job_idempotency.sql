-- A repeated `valled schedule` with the same idempotency key returns the
-- original dispatch instead of creating a second job. Transform jobs keep
-- their own selection table (it also pins the revision); this covers every
-- other scheduled job.
CREATE TABLE scheduled_job_idempotency (
    job_id uuid PRIMARY KEY REFERENCES jobs (id),
    world_id text NOT NULL,
    binding_id text NOT NULL,
    scope_key text NOT NULL,
    idempotency_key text NOT NULL,
    request_digest text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (world_id, binding_id, scope_key, idempotency_key)
);

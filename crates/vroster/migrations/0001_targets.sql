CREATE TABLE vroster_targets (
    id UUID PRIMARY KEY,
    namespace TEXT NOT NULL,
    route_id TEXT NOT NULL,
    target_key TEXT NOT NULL,
    payload JSONB NOT NULL CHECK (jsonb_typeof(payload) = 'object' AND octet_length(payload::text) <= 4096),
    enabled BOOLEAN NOT NULL DEFAULT TRUE,
    next_due_at TIMESTAMPTZ,
    repeat_every_seconds BIGINT CHECK (repeat_every_seconds IS NULL OR repeat_every_seconds BETWEEN 1 AND 315360000),
    generation BIGINT NOT NULL DEFAULT 0,
    last_enqueued_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (namespace, route_id, target_key)
);

CREATE INDEX vroster_due ON vroster_targets (namespace, next_due_at, id)
    WHERE enabled AND next_due_at IS NOT NULL;

CREATE TABLE vroster_outbox (
    job_id UUID PRIMARY KEY,
    target_id UUID NOT NULL REFERENCES vroster_targets(id),
    generation BIGINT NOT NULL,
    namespace TEXT NOT NULL,
    route_id TEXT NOT NULL,
    subject TEXT NOT NULL,
    envelope JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    published_at TIMESTAMPTZ,
    UNIQUE (target_id, generation)
);

CREATE INDEX vroster_outbox_pending ON vroster_outbox (namespace, route_id, created_at, job_id)
    WHERE published_at IS NULL;

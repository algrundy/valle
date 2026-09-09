-- Event-driven runtime status projection.
--
-- Replaces valled's periodic runtime-status reconciliation with a durable
-- NATS JetStream consumer that projects `RuntimeEventEnvelope` messages into
-- these tables transactionally. `runtime_event_inbox` is an immutable
-- receipt log that makes redelivery idempotent and gives provenance;
-- `runtime_observations` is the current-state read model the aggregate
-- runner/deployment status (in `deployment_workers` / `system_deployments`)
-- is recomputed from.

CREATE TABLE runtime_event_inbox (
    event_id text PRIMARY KEY,
    deployment_id uuid NOT NULL,
    worker_id text NOT NULL,
    instance_id text NOT NULL,
    sequence bigint NOT NULL,
    occurred_at timestamptz NOT NULL,
    received_at timestamptz NOT NULL DEFAULT now(),
    payload jsonb NOT NULL
);

CREATE INDEX runtime_event_inbox_by_worker ON runtime_event_inbox (deployment_id, worker_id, occurred_at);
CREATE INDEX runtime_event_inbox_by_instance ON runtime_event_inbox (instance_id);

CREATE TABLE runtime_observations (
    deployment_id uuid NOT NULL,
    worker_id text NOT NULL,
    instance_id text NOT NULL,
    instance_name text NOT NULL,
    runtime_kind text NOT NULL,
    replica integer,
    plan_digest text NOT NULL,
    status text NOT NULL CHECK (status IN ('starting', 'healthy', 'stopping', 'stopped', 'failed')),
    last_sequence bigint NOT NULL,
    last_event_at timestamptz NOT NULL,
    last_seen_at timestamptz NOT NULL,
    last_error text,
    PRIMARY KEY (deployment_id, worker_id, instance_id),
    FOREIGN KEY (deployment_id, worker_id)
        REFERENCES deployment_workers(deployment_id, worker_id)
        ON DELETE CASCADE
);

CREATE INDEX runtime_observations_by_worker ON runtime_observations (deployment_id, worker_id);
CREATE INDEX runtime_observations_last_seen ON runtime_observations (last_seen_at);
CREATE INDEX runtime_observations_status ON runtime_observations (status) WHERE status != 'stopped';

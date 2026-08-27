CREATE TABLE component_releases (
    component_id text NOT NULL,
    version text NOT NULL,
    abi text NOT NULL,
    release jsonb NOT NULL,
    active boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (component_id, version)
);

CREATE UNIQUE INDEX one_active_component_release
    ON component_releases (component_id)
    WHERE active;

CREATE TABLE jobs (
    id uuid PRIMARY KEY,
    execution_id uuid NOT NULL,
    subsystem text NOT NULL,
    scope jsonb NOT NULL,
    payload jsonb NOT NULL,
    status text NOT NULL DEFAULT 'queued',
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX jobs_by_execution ON jobs (execution_id);

CREATE TABLE dispatch_outbox (
    id uuid PRIMARY KEY,
    job_id uuid NOT NULL REFERENCES jobs(id),
    subject text NOT NULL,
    payload jsonb NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    available_at timestamptz NOT NULL DEFAULT now(),
    claimed_by uuid,
    claimed_until timestamptz,
    last_error text,
    published_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX unpublished_dispatch_outbox
    ON dispatch_outbox (available_at, created_at)
    WHERE published_at IS NULL;

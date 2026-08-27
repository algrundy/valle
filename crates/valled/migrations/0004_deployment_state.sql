ALTER TABLE system_manifests
    ADD COLUMN status text NOT NULL DEFAULT 'staged'
    CHECK (status IN ('staged', 'active', 'deployment_failed'));

CREATE TABLE deployment_workers (
    deployment_id uuid NOT NULL,
    manifest_digest text NOT NULL REFERENCES system_manifests(digest),
    worker_id text NOT NULL,
    worker_kind text NOT NULL,
    generation bigint NOT NULL DEFAULT 1,
    minimum_replicas integer NOT NULL CHECK (minimum_replicas >= 0),
    maximum_replicas integer NOT NULL CHECK (maximum_replicas >= minimum_replicas),
    desired_replicas integer NOT NULL CHECK (desired_replicas >= 0),
    input_subject text,
    output_subject text,
    plan_bucket text,
    plan_key text,
    plan_digest text,
    status text NOT NULL,
    last_error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (deployment_id, worker_id)
);

CREATE TABLE deployment_instances (
    deployment_id uuid NOT NULL,
    worker_id text NOT NULL,
    replica integer NOT NULL,
    container_id text NOT NULL,
    container_name text NOT NULL,
    status text NOT NULL,
    observed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (deployment_id, worker_id, replica),
    FOREIGN KEY (deployment_id, worker_id)
        REFERENCES deployment_workers(deployment_id, worker_id)
);

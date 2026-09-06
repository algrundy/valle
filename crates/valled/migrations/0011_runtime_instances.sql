-- Runtime instances valled actuates itself.
--
-- Migration 0005 dropped `deployment_instances` because under Kubernetes the
-- cluster agent owns runtime identity and valled only records desired state.
-- The local Docker actuator is the opposite case: valled creates the
-- containers, so it is the only component that can say what exists. This
-- table is deliberately scoped to that — it is keyed by the runner it belongs
-- to and names the runtime that produced it, so a future actuator can be
-- added without either owning the other's rows.

CREATE TABLE runtime_instances (
    deployment_id uuid NOT NULL,
    worker_id text NOT NULL,
    replica integer NOT NULL CHECK (replica >= 0),
    runtime_kind text NOT NULL,
    instance_id text NOT NULL,
    instance_name text NOT NULL,
    observed_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (deployment_id, worker_id, replica),
    FOREIGN KEY (deployment_id, worker_id)
        REFERENCES deployment_workers(deployment_id, worker_id)
        ON DELETE CASCADE
);

CREATE INDEX runtime_instances_by_deployment ON runtime_instances (deployment_id);
CREATE INDEX runtime_instances_by_name ON runtime_instances (instance_name);

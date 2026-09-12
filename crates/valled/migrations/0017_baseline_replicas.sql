-- Baseline-centered replica capacity: `deployment_workers` gains an explicit
-- `baseline_replicas` column alongside the existing `minimum_replicas` /
-- `maximum_replicas` / `desired_replicas`. The immutable deployment plan now
-- carries policy (baseline + elasticity + scale-to-zero); PostgreSQL is the
-- sole owner of the mutable `desired_replicas` runtime target.

ALTER TABLE deployment_workers ADD COLUMN baseline_replicas integer;

UPDATE deployment_workers
    SET baseline_replicas = LEAST(GREATEST(desired_replicas, minimum_replicas), maximum_replicas);

ALTER TABLE deployment_workers ALTER COLUMN baseline_replicas SET NOT NULL;

ALTER TABLE deployment_workers
    ADD CONSTRAINT deployment_workers_baseline_within_bounds
        CHECK (minimum_replicas <= baseline_replicas AND baseline_replicas <= maximum_replicas),
    ADD CONSTRAINT deployment_workers_desired_within_bounds
        CHECK (minimum_replicas <= desired_replicas AND desired_replicas <= maximum_replicas);

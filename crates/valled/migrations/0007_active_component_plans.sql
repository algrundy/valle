-- Component-oriented replacement for the pre-Virlang-v2 lane plan registry.
CREATE TABLE active_component_plans (
    subsystem_id text NOT NULL,
    component_id text NOT NULL,
    plan_digest text NOT NULL,
    plan jsonb NOT NULL,
    activated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (subsystem_id, component_id)
);

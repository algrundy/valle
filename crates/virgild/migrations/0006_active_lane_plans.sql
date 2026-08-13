-- Trusted control-plane authority for scheduling: the currently active
-- LanePlan per (subsystem_id, lane_id). ControlPlane::schedule resolves
-- component identity, permitted contracts/capabilities, and maximum
-- invocation limits from here rather than from caller-supplied fields.
CREATE TABLE active_lane_plans (
    subsystem_id text NOT NULL,
    lane_id text NOT NULL,
    plan_digest text NOT NULL,
    plan jsonb NOT NULL,
    activated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (subsystem_id, lane_id)
);

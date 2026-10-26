-- Bounded missions: one exclusive acquisition with a deadline, owned from
-- acceptance to a terminal state by Valled's mission coordinator. VAPI only
-- inserts accepted missions and records cancellation requests; it never
-- advances a mission, so a disconnected client or a restarted VAPI cannot
-- abandon one.
CREATE TABLE missions (
    mission_id UUID PRIMARY KEY,
    space_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    -- Digest of everything the caller asked for, so a replayed key with a
    -- different request is a conflict rather than a silent replay.
    request_digest TEXT NOT NULL,
    composition_id TEXT NOT NULL,
    composition_revision BIGINT NOT NULL,
    world_id TEXT NOT NULL,
    system_id TEXT NOT NULL,
    binding_id TEXT NOT NULL,
    -- The physical resource this mission holds exclusively while active,
    -- e.g. `hackrf:0000000000000000a06063c8234e925f`.
    resource_key TEXT NOT NULL,
    -- The immutable request object the job carries (a TypedObjectRef).
    input JSONB NOT NULL,
    -- The request document itself, for display.
    parameters JSONB NOT NULL,
    state TEXT NOT NULL,
    detail TEXT,
    deadline_at TIMESTAMPTZ NOT NULL,
    cancel_requested_at TIMESTAMPTZ,
    -- Why an active mission is being stopped: `requested` or `deadline`.
    stop_cause TEXT,
    stop_signalled_at TIMESTAMPTZ,
    execution_id TEXT NOT NULL,
    trace_id TEXT NOT NULL,
    job_id TEXT,
    dispatch_id UUID,
    -- PublishedOutput references from the job's result envelope.
    outputs JSONB,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at TIMESTAMPTZ,
    CONSTRAINT missions_state_known CHECK (state IN (
        'accepted', 'dispatched', 'running', 'stopping',
        'completed', 'failed', 'cancelled', 'expired'
    )),
    CONSTRAINT missions_stop_cause_known CHECK (stop_cause IS NULL OR stop_cause IN ('requested', 'deadline')),
    CONSTRAINT missions_idempotency UNIQUE (space_id, idempotency_key)
);

-- Exclusive ownership: at most one active mission per physical resource,
-- across every world, binding and client. Vrf's kernel device lock remains
-- the backstop for processes outside Valle.
CREATE UNIQUE INDEX missions_one_active_per_resource
    ON missions (resource_key)
    WHERE state IN ('accepted', 'dispatched', 'running', 'stopping');

CREATE INDEX missions_active_by_deadline
    ON missions (deadline_at)
    WHERE state IN ('accepted', 'dispatched', 'running', 'stopping');

CREATE INDEX missions_by_job ON missions (job_id) WHERE job_id IS NOT NULL;
CREATE INDEX missions_by_space ON missions (space_id, created_at DESC);

CREATE TABLE mission_events (
    sequence BIGSERIAL PRIMARY KEY,
    mission_id UUID NOT NULL REFERENCES missions (mission_id),
    state TEXT NOT NULL,
    detail TEXT,
    occurred_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX mission_events_by_mission ON mission_events (mission_id, sequence);

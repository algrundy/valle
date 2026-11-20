pub const ACTIVATE_MANIFEST: &str =
    "UPDATE system_manifests SET status='active' WHERE digest=$1 AND status='staged'";

pub const FAIL_MANIFEST_DEPLOYMENT: &str =
    "UPDATE system_manifests SET status='deployment_failed' WHERE digest=$1 AND status='staged'";

pub const CLAIM_DISPATCH_OUTBOX: &str = r#"
WITH candidates AS (
    SELECT id FROM dispatch_outbox
    WHERE published_at IS NULL
      AND (claimed_until IS NULL OR claimed_until < now())
      AND available_at <= now()
    ORDER BY created_at
    FOR UPDATE SKIP LOCKED
    LIMIT $2
)
UPDATE dispatch_outbox AS outbox
SET claimed_by = $1, claimed_until = now() + interval '30 seconds',
    attempts = attempts + 1
FROM candidates
WHERE outbox.id = candidates.id
RETURNING 'dispatch'::text AS source, outbox.id, outbox.subject, outbox.payload, outbox.attempts
"#;

pub const CLAIM_CONTROL_OUTBOX: &str = r#"
WITH candidates AS (
    SELECT id FROM control_outbox
    WHERE published_at IS NULL
      AND (claimed_until IS NULL OR claimed_until < now())
      AND available_at <= now()
    ORDER BY created_at
    FOR UPDATE SKIP LOCKED
    LIMIT $2
)
UPDATE control_outbox AS outbox
SET claimed_by = $1, claimed_until = now() + interval '30 seconds',
    attempts = attempts + 1
FROM candidates
WHERE outbox.id = candidates.id
RETURNING 'control'::text AS source, outbox.id, outbox.subject, outbox.payload, outbox.attempts
"#;

pub const MARK_DISPATCH_PUBLISHED: &str = r#"
UPDATE dispatch_outbox SET published_at = now(), claimed_by = NULL,
    claimed_until = NULL WHERE id = $1
"#;

pub const MARK_CONTROL_PUBLISHED: &str = r#"
UPDATE control_outbox SET published_at = now(), claimed_by = NULL,
    claimed_until = NULL WHERE id = $1
"#;

pub const RELEASE_DISPATCH_CLAIM: &str = r#"
UPDATE dispatch_outbox
SET claimed_by = NULL, claimed_until = NULL,
    available_at = now() + make_interval(secs => LEAST(300, attempts * attempts)),
    last_error = $2
WHERE id = $1
"#;

pub const RELEASE_CONTROL_CLAIM: &str = r#"
UPDATE control_outbox
SET claimed_by = NULL, claimed_until = NULL,
    available_at = now() + make_interval(secs => LEAST(300, attempts * attempts)),
    last_error = $2
WHERE id = $1
"#;

pub const DEACTIVATE_RELEASES: &str =
    "UPDATE component_releases SET active=false WHERE component_id=$1";

pub const ACTIVATE_RELEASE: &str =
    "UPDATE component_releases SET active=true WHERE component_id=$1 AND version=$2";

pub const CLAIM_SUBMISSIONS: &str = r#"
WITH candidates AS (
    SELECT id
    FROM virlang_submissions
    WHERE status = 'pending'
       OR (status = 'compiling' AND claimed_until < now())
    ORDER BY created_at
    FOR UPDATE SKIP LOCKED
    LIMIT $2
)
UPDATE virlang_submissions AS submission
SET status = 'compiling',
    claimed_by = $1,
    claimed_until = now() + interval '30 seconds',
    claimed_at = now(),
    attempts = attempts + 1
FROM candidates
WHERE submission.id = candidates.id
RETURNING submission.id, submission.source, submission.source_digest, submission.profile,
          submission.author_plane, submission.tenant_id,
          submission.submitted_by
"#;

pub const COMPLETE_SUBMISSION: &str = r#"
UPDATE virlang_submissions
SET status = 'compiled', manifest_digest = $2, diagnostics = NULL,
    claimed_by = NULL, claimed_until = NULL, completed_at = now()
WHERE id = $1 AND status = 'deploying'
"#;

pub const REJECT_SUBMISSION: &str = r#"
UPDATE virlang_submissions
SET status = 'rejected', diagnostics = $2,
    claimed_by = NULL, claimed_until = NULL, completed_at = now()
WHERE id = $1 AND status IN ('compiling', 'deploying')
"#;

pub const SET_RUNNER_RUNTIME_STATUS: &str = r#"
UPDATE deployment_workers
SET status = $3, last_error = $4
WHERE deployment_id = $1 AND worker_id = $2
"#;

// Runtime observations can arrive after stop intent or cleanup. They must
// never overwrite the status written by those lifecycle operations.
pub const SET_DEPLOYMENT_RUNTIME_STATUS: &str =
    "UPDATE system_deployments SET status = $2 WHERE id = $1 AND desired_state = 'running'";

pub const DELETE_RUNTIME_INSTANCES: &str =
    "DELETE FROM runtime_instances WHERE deployment_id = $1 AND worker_id = $2";

pub const MARK_SUBMISSION_DEPLOYING: &str = r#"
UPDATE virlang_submissions
SET status = 'deploying', manifest_digest = $2, claimed_until = $3
WHERE id = $1 AND status = 'compiling'
"#;

// A draining revision keeps serving (desired_state stays 'running') until
// its consumers are confirmed empty; only activation_state changes here.
pub const DRAIN_ACTIVE_DEPLOYMENT: &str = r#"
UPDATE system_deployments
SET activation_state = 'draining'
WHERE id = $1 AND activation_state = 'active'
"#;

// The WHERE clause is the promotion-time health confirmation: 0 rows
// affected means the candidate is missing, already handled, or not yet
// healthy, and the caller must abort the whole promotion transaction.
pub const PROMOTE_CANDIDATE_DEPLOYMENT: &str = r#"
UPDATE system_deployments
SET activation_state = 'active'
WHERE id = $1 AND activation_state = 'candidate' AND desired_state = 'running' AND status = 'healthy'
"#;

pub const FINISH_DRAINING_DEPLOYMENT: &str = r#"
UPDATE system_deployments
SET desired_state = 'stopped', activation_state = 'inactive', status = 'stopping'
WHERE id = $1 AND activation_state = 'draining'
"#;

// Candidate never took over routing (activation_state flips straight to
// 'inactive'), so the previously active revision is never touched.
pub const ABORT_CANDIDATE_DEPLOYMENT: &str = r#"
UPDATE system_deployments
SET desired_state = 'stopped',
    activation_state = 'inactive',
    status = 'failed',
    runtime_error = $2
WHERE id = $1 AND activation_state = 'candidate'
"#;

pub const RECORD_ABORT_CLEANUP_FAILURE: &str = r#"
UPDATE system_deployments
SET runtime_error = $2
WHERE id = $1 AND activation_state = 'inactive' AND status = 'failed' AND stopped_at IS NULL
"#;

pub const FINISH_ABORT_CANDIDATE_DEPLOYMENT: &str = r#"
UPDATE system_deployments
SET stopped_at = now()
WHERE id = $1 AND activation_state = 'inactive' AND status = 'failed' AND stopped_at IS NULL
"#;

pub const REQUEST_UNDEPLOY_WORLD: &str = r#"
UPDATE system_deployments
SET desired_state = 'stopped',
    activation_state = 'inactive',
    status = 'stopping',
    stop_requested_at = now(),
    runtime_error = NULL
WHERE system_id = $1 AND desired_state = 'running'
RETURNING id
"#;

pub const REQUEST_UNDEPLOY_DEPLOYMENT: &str = r#"
UPDATE system_deployments
SET desired_state = 'stopped',
    activation_state = 'inactive',
    status = 'stopping',
    stop_requested_at = now(),
    runtime_error = NULL
WHERE id = $1 AND desired_state = 'running'
RETURNING id, system_id
"#;

pub const FINISH_UNDEPLOY_DEPLOYMENT: &str = r#"
UPDATE system_deployments
SET status = 'stopped',
    stopped_at = now(),
    runtime_error = NULL
WHERE id = $1 AND desired_state = 'stopped' AND status = 'stopping'
"#;

pub const RECORD_UNDEPLOY_FAILURE: &str = r#"
UPDATE system_deployments
SET status = 'stopping',
    runtime_error = $2
WHERE id = $1 AND desired_state = 'stopped' AND status = 'stopping'
"#;

pub const STOP_DEPLOYMENT_WORKERS: &str =
    "UPDATE deployment_workers SET status = 'stopped' WHERE deployment_id = $1";

pub const DELETE_DEPLOYMENT_RUNTIME_INSTANCES: &str =
    "DELETE FROM runtime_instances WHERE deployment_id = $1";

pub const DELETE_WORLD_ACTIVE_SYSTEM_PLANS: &str =
    "DELETE FROM active_ecs_system_plans WHERE world_id = $1";

pub const SET_RUNTIME_OBSERVATION_STALE_IF_CURRENT: &str = r#"
UPDATE runtime_observations
SET status = 'failed', last_error = $6
WHERE deployment_id = $1 AND worker_id = $2 AND instance_id = $3
  AND last_sequence = $4 AND last_seen_at = $5
  AND status NOT IN ('stopped', 'failed')
"#;

// Moves (or creates) a transform id's active pointer. Revisions themselves are
// never updated; the generation trigger bumps the namespace in this same
// transaction.
pub const ACTIVATE_TRANSFORM_REVISION: &str = r#"
INSERT INTO transform_active_revisions
    (tenant_id, space_id, transform_id, revision, activated_by, activated_at)
VALUES ($1, $2, $3, $4, $5, now())
ON CONFLICT (tenant_id, space_id, transform_id) DO UPDATE
SET revision = EXCLUDED.revision,
    activated_by = EXCLUDED.activated_by,
    activated_at = now()
"#;

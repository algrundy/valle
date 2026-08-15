//! Runtime SQL lives here so schema-facing queries can be reviewed and edited
//! without digging through daemon control flow. Values remain parameterized;
//! never interpolate identifiers or user input into these strings.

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
WHERE id = $1 AND status = 'compiling'
"#;

pub const REJECT_SUBMISSION: &str = r#"
UPDATE virlang_submissions
SET status = 'rejected', diagnostics = $2,
    claimed_by = NULL, claimed_until = NULL, completed_at = now()
WHERE id = $1 AND status = 'compiling'
"#;

pub const INSERT_MANIFEST: &str = r#"
INSERT INTO system_manifests
    (digest, source_digest, source_size,
     manifest_size, manifest, manifest_bytes)
VALUES ($1, $2, $3, $4, $5, $6)
ON CONFLICT (digest) DO NOTHING
"#;

pub const INSERT_MANIFEST_SUBSYSTEM: &str = r#"
INSERT INTO system_manifest_subsystems (manifest_digest, subsystem_id, ordinal)
VALUES ($1, $2, $3)
ON CONFLICT (manifest_digest, subsystem_id) DO NOTHING
"#;

pub const INSERT_NODE: &str = r#"
INSERT INTO system_nodes
    (manifest_digest, node_id, node_kind, subsystem_id, detail)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT DO NOTHING
"#;

pub const INSERT_EDGE: &str = r#"
INSERT INTO system_edges (manifest_digest, subsystem_id, contract, producer, consumer)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT DO NOTHING
"#;

pub const INSERT_RESOURCE_OWNER: &str = r#"
INSERT INTO system_resource_owners
    (manifest_digest, subsystem_id, resource, owner_id, owner_kind)
VALUES ($1, $2, $3, $4, $5)
ON CONFLICT DO NOTHING
"#;

pub const ACTIVATE_MANIFEST: &str =
    "UPDATE system_manifests SET status='active' WHERE digest=$1 AND status='staged'";
pub const FAIL_MANIFEST_DEPLOYMENT: &str =
    "UPDATE system_manifests SET status='deployment_failed' WHERE digest=$1 AND status='staged'";
pub const INSERT_SYSTEM_DEPLOYMENT: &str = r#"
INSERT INTO system_deployments
    (id, manifest_digest, subsystem_id, tenant_id, target_cohort, status)
-- Virgild emits an intent; only an external runtime agent may make it active.
VALUES ($1, $2, $3, $4, 'default', 'planned')
"#;
pub const INSERT_DEPLOYMENT_WORKER: &str = r#"
INSERT INTO deployment_workers
    (deployment_id, manifest_digest, worker_id, worker_kind,
     minimum_replicas, maximum_replicas, desired_replicas,
     input_subject, output_subject, plan_bucket, plan_key, plan_digest, status)
VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)
"#;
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

pub const REGISTER_RELEASE: &str = r#"
INSERT INTO component_releases (component_id, version, abi, release)
VALUES ($1, $2, $3, $4)
ON CONFLICT (component_id, version) DO UPDATE
SET release = component_releases.release
WHERE component_releases.release = EXCLUDED.release
"#;
pub const RELEASE_EXISTS: &str =
    "SELECT EXISTS(SELECT 1 FROM component_releases WHERE component_id=$1 AND version=$2)";
pub const DEACTIVATE_RELEASES: &str =
    "UPDATE component_releases SET active=false WHERE component_id=$1";
pub const ACTIVATE_RELEASE: &str =
    "UPDATE component_releases SET active=true WHERE component_id=$1 AND version=$2";
pub const RESOLVE_RELEASE: &str = r#"
SELECT release FROM component_releases
WHERE component_id=$1
  AND (($2::text IS NOT NULL AND version=$2) OR ($2 IS NULL AND active))
LIMIT 1
"#;
pub const INSERT_JOB: &str =
    "INSERT INTO jobs (id,execution_id,subsystem,scope,payload) VALUES ($1,$2,$3,$4,$5)";
pub const INSERT_DISPATCH: &str =
    "INSERT INTO dispatch_outbox (id,job_id,subject,payload) VALUES ($1,$2,$3,$4)";

pub const UPSERT_ACTIVE_COMPONENT_PLAN: &str = r#"
INSERT INTO active_component_plans (subsystem_id, component_id, plan_digest, plan, activated_at)
VALUES ($1, $2, $3, $4, now())
ON CONFLICT (subsystem_id, component_id) DO UPDATE
SET plan_digest = EXCLUDED.plan_digest, plan = EXCLUDED.plan, activated_at = now()
"#;
pub const SELECT_ACTIVE_COMPONENT_PLAN: &str =
    "SELECT plan FROM active_component_plans WHERE subsystem_id = $1 AND component_id = $2";

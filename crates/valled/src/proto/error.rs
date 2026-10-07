#[derive(Debug, thiserror::Error)]
pub enum ControlPlaneError {
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
    #[error("component release not found: {component_id}@{version}")]
    ReleaseNotFound {
        component_id: String,
        version: String,
    },
    #[error("no active release for component {0}")]
    NoActiveRelease(String),
    #[error("invalid control-plane request: {0}")]
    Invalid(String),
    #[error(
        "idempotency key `{key}` was already used by `{submitted_by}` with different submission data ({differences})"
    )]
    IdempotencyConflict {
        submitted_by: String,
        key: String,
        differences: String,
    },
    #[error("world `{world_id}` already has an active deployment or an unfinished submission")]
    WorldAlreadyDeployed { world_id: String },
    #[error("transform unavailable: {0}")]
    TransformUnavailable(String),
    #[error(
        "idempotency key `{key}` was already used for binding `{binding_id}` with different inputs"
    )]
    JobIdempotencyConflict { binding_id: String, key: String },
    #[error("serialization failed: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("Postgres operation failed: {0}")]
    Postgres(#[from] sqlx::Error),
    #[error("message publication failed: {0}")]
    Publication(String),
    #[error("conflict: {0}")]
    Conflict(String),
}

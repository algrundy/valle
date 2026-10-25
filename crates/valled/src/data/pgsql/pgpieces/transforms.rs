//! The operator-owned transform catalog: immutable revisions, a movable
//! active pointer per transform id, and the deployment checks that keep a
//! transform binding from going live with nothing it can run.

use async_trait::async_trait;
use serde::Serialize;
use sqlx::{PgConnection, Row, postgres::PgRow};
use valle_core::{
    objects::ContentDigest,
    services::{TransformNamespace, TransformRef, VerifiedTransformDefinition},
};

use crate::{
    data::pgsql::{
        postgres::PostgresRepository,
        queries::{
            insert::INSERT_TRANSFORM_REVISION,
            select::{
                ACTIVE_COMPATIBLE_TRANSFORM_EXISTS, SELECT_ACTIVE_TRANSFORM_REVISION,
                SELECT_TRANSFORM_CATALOG_GENERATION, SELECT_TRANSFORM_REVISION,
                SELECT_TRANSFORM_REVISION_BY_DIGEST,
            },
            update::ACTIVATE_TRANSFORM_REVISION,
        },
    },
    deploy::actuate::TransformCatalogPreflight,
    proto::{
        deploy::DeploymentPlan,
        error::ControlPlaneError,
        transform::{
            TransformBindingAuthority, TransformRevisionRecord, deployment_transform_bindings,
            revision_record,
        },
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformRegistrationOutcome {
    Created,
    /// The exact same bytes were already registered under this revision.
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformRegistration {
    pub reference: TransformRef,
    pub outcome: TransformRegistrationOutcome,
}

impl PostgresRepository {
    /// Stores one definition revision under `namespace`. Re-registering the
    /// identical bytes is a no-op; the same id and revision with any other
    /// bytes is refused, because a queued job may already be pinned to the
    /// original digest.
    pub async fn register_transform(
        &self,
        namespace: &TransformNamespace,
        bytes: &[u8],
        registered_by: &str,
    ) -> Result<TransformRegistration, ControlPlaneError> {
        namespace.validate().map_err(invalid)?;
        validate_operator(registered_by)?;
        let verified = VerifiedTransformDefinition::parse(bytes).map_err(invalid)?;
        let definition = &verified.definition;

        let mut transaction = self.pool.begin().await?;
        let inserted = sqlx::query(INSERT_TRANSFORM_REVISION)
            .bind(&namespace.tenant_id)
            .bind(&namespace.space_id)
            .bind(&definition.id)
            .bind(revision_column(definition.revision)?)
            .bind(verified.digest.hex())
            .bind(bytes)
            .bind(definition.input_contract.as_str())
            .bind(definition.output_contract.as_str())
            .bind(registered_by)
            .execute(&mut *transaction)
            .await?
            .rows_affected();
        let outcome = if inserted == 1 {
            TransformRegistrationOutcome::Created
        } else {
            let existing = revision(
                &mut transaction,
                namespace,
                &definition.id,
                definition.revision,
            )
            .await?;
            match existing {
                Some(existing) if existing.definition == bytes => {
                    TransformRegistrationOutcome::Unchanged
                }
                Some(_) => {
                    return Err(ControlPlaneError::Invalid(format!(
                        "transform `{}` revision {} is immutable and already has different bytes",
                        definition.id, definition.revision
                    )));
                }
                None => {
                    return Err(ControlPlaneError::Invalid(format!(
                        "transform `{}` revision {} conflicts with an existing digest",
                        definition.id, definition.revision
                    )));
                }
            }
        };
        transaction.commit().await?;
        Ok(TransformRegistration {
            reference: verified.reference(),
            outcome,
        })
    }

    /// Points `transform_id` at an already registered revision. The stored
    /// bytes are re-verified first: a revision whose digest, identity, or
    /// contracts disagree with its declared metadata cannot become active.
    pub async fn activate_transform(
        &self,
        namespace: &TransformNamespace,
        transform_id: &str,
        revision_number: u32,
        activated_by: &str,
    ) -> Result<TransformRevisionRecord, ControlPlaneError> {
        namespace.validate().map_err(invalid)?;
        validate_operator(activated_by)?;
        let mut transaction = self.pool.begin().await?;
        let record = revision(&mut transaction, namespace, transform_id, revision_number)
            .await?
            .ok_or_else(|| {
                ControlPlaneError::TransformUnavailable(format!(
                    "transform `{transform_id}` revision {revision_number} is not registered in \
                     {}/{}",
                    namespace.tenant_id, namespace.space_id
                ))
            })?;
        record.verify().map_err(invalid)?;
        sqlx::query(ACTIVATE_TRANSFORM_REVISION)
            .bind(&namespace.tenant_id)
            .bind(&namespace.space_id)
            .bind(transform_id)
            .bind(revision_column(revision_number)?)
            .bind(activated_by)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(record)
    }

    /// The revision `transform_id` currently resolves to, verified.
    pub async fn resolve_active_transform(
        &self,
        namespace: &TransformNamespace,
        transform_id: &str,
    ) -> Result<TransformRevisionRecord, ControlPlaneError> {
        let mut connection = self.pool.acquire().await?;
        active_transform(&mut connection, namespace, transform_id).await
    }

    /// One exact revision by digest, verified. Revisions stay resolvable after
    /// the active pointer moves, so queued jobs and retries keep working.
    pub async fn resolve_transform_digest(
        &self,
        namespace: &TransformNamespace,
        digest: &ContentDigest,
    ) -> Result<TransformRevisionRecord, ControlPlaneError> {
        let row = sqlx::query(SELECT_TRANSFORM_REVISION_BY_DIGEST)
            .bind(&namespace.tenant_id)
            .bind(&namespace.space_id)
            .bind(digest.hex())
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| {
                ControlPlaneError::TransformUnavailable(format!(
                    "no transform with digest {} in {}/{}",
                    digest.hex(),
                    namespace.tenant_id,
                    namespace.space_id
                ))
            })?;
        let record = record_from_row(namespace, &row)?;
        record.verify().map_err(invalid)?;
        Ok(record)
    }

    /// The namespace's catalog generation, or `None` before anything was
    /// registered in it.
    pub async fn transform_catalog_generation(
        &self,
        namespace: &TransformNamespace,
    ) -> Result<Option<i64>, ControlPlaneError> {
        Ok(
            sqlx::query_scalar::<_, i64>(SELECT_TRANSFORM_CATALOG_GENERATION)
                .bind(&namespace.tenant_id)
                .bind(&namespace.space_id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    /// Deployment preflight: every binding has at least one active transform
    /// with exactly its contracts in its own namespace.
    pub async fn preflight_transform_bindings(
        &self,
        bindings: &[TransformBindingAuthority],
    ) -> Result<(), ControlPlaneError> {
        let mut connection = self.pool.acquire().await?;
        for binding in bindings {
            require_active_compatible(&mut connection, binding).await?;
        }
        Ok(())
    }
}

#[async_trait]
impl TransformCatalogPreflight for PostgresRepository {
    async fn preflight(&self, bindings: &[TransformBindingAuthority]) -> anyhow::Result<()> {
        Ok(self.preflight_transform_bindings(bindings).await?)
    }
}

/// The promotion-time recheck, run inside the promotion transaction so a
/// failure rolls back with it and leaves the previous revision active.
pub async fn preflight_deployment_transforms(
    connection: &mut PgConnection,
    deployment: &DeploymentPlan,
) -> Result<(), ControlPlaneError> {
    for binding in deployment_transform_bindings(deployment).map_err(invalid)? {
        require_active_compatible(connection, &binding).await?;
    }
    Ok(())
}

pub async fn active_transform(
    connection: &mut PgConnection,
    namespace: &TransformNamespace,
    transform_id: &str,
) -> Result<TransformRevisionRecord, ControlPlaneError> {
    let row = sqlx::query(SELECT_ACTIVE_TRANSFORM_REVISION)
        .bind(&namespace.tenant_id)
        .bind(&namespace.space_id)
        .bind(transform_id)
        .fetch_optional(&mut *connection)
        .await?
        .ok_or_else(|| {
            ControlPlaneError::TransformUnavailable(format!(
                "transform `{transform_id}` has no active revision in {}/{}",
                namespace.tenant_id, namespace.space_id
            ))
        })?;
    let record = record_from_row(namespace, &row)?;
    record.verify().map_err(invalid)?;
    Ok(record)
}

async fn require_active_compatible(
    connection: &mut PgConnection,
    binding: &TransformBindingAuthority,
) -> Result<(), ControlPlaneError> {
    let exists = sqlx::query_scalar::<_, bool>(ACTIVE_COMPATIBLE_TRANSFORM_EXISTS)
        .bind(&binding.namespace.tenant_id)
        .bind(&binding.namespace.space_id)
        .bind(binding.input_contract.as_str())
        .bind(binding.output_contract.as_str())
        .fetch_one(&mut *connection)
        .await?;
    if !exists {
        return Err(ControlPlaneError::TransformUnavailable(format!(
            "transform binding `{}` in world `{}` has no active transform from `{}` to `{}` in \
             {}/{}",
            binding.binding_id,
            binding.world_id,
            binding.input_contract.as_str(),
            binding.output_contract.as_str(),
            binding.namespace.tenant_id,
            binding.namespace.space_id
        )));
    }
    Ok(())
}

async fn revision(
    connection: &mut PgConnection,
    namespace: &TransformNamespace,
    transform_id: &str,
    revision_number: u32,
) -> Result<Option<TransformRevisionRecord>, ControlPlaneError> {
    sqlx::query(SELECT_TRANSFORM_REVISION)
        .bind(&namespace.tenant_id)
        .bind(&namespace.space_id)
        .bind(transform_id)
        .bind(revision_column(revision_number)?)
        .fetch_optional(&mut *connection)
        .await?
        .map(|row| record_from_row(namespace, &row))
        .transpose()
}

fn record_from_row(
    namespace: &TransformNamespace,
    row: &PgRow,
) -> Result<TransformRevisionRecord, ControlPlaneError> {
    revision_record(
        namespace.clone(),
        row.try_get("transform_id")?,
        row.try_get("revision")?,
        row.try_get::<&str, _>("digest")?,
        row.try_get("input_contract")?,
        row.try_get("output_contract")?,
        row.try_get("definition")?,
    )
    .map_err(invalid)
}

fn revision_column(revision: u32) -> Result<i32, ControlPlaneError> {
    i32::try_from(revision)
        .ok()
        .filter(|revision| *revision > 0)
        .ok_or_else(|| ControlPlaneError::Invalid("transform revision is out of range".into()))
}

fn validate_operator(operator: &str) -> Result<(), ControlPlaneError> {
    if operator.is_empty()
        || operator.len() > 128
        || !operator
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':'))
    {
        return Err(ControlPlaneError::Invalid(
            "operator identity must be 1-128 characters of [A-Za-z0-9._:-]".into(),
        ));
    }
    Ok(())
}

fn invalid(error: anyhow::Error) -> ControlPlaneError {
    ControlPlaneError::Invalid(error.to_string())
}

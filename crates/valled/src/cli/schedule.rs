//! `valled schedule --file work.json` — the missing initial-work command.
//!
//! The scheduling logic already lived in [`crate::service::ControlPlane`];
//! nothing exposed it. This is a thin, deliberately dumb front end: it reads a
//! work file, converts it into a [`ScheduleRequest`], and hands it over. The
//! caller supplies *what to run it on*, never *what it may do* — capability
//! and limit authority comes from the active runner plan, and `ScheduleRequest`
//! has no field through which a caller could widen it.

use std::{path::Path, sync::Arc};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use valle_core::{
    context::{DataScope, ExecutionContext, TenantContext, TenantId},
    jobs::TypedObjectRef,
};

use crate::{
    data::pgsql::postgres::PostgresRepository, proto::domain::ScheduleRequest,
    service::ControlPlane,
};

use super::ScheduleArgs;

/// Upper bound for one work file.
pub const MAX_WORK_BYTES: usize = 1024 * 1024;

/// The on-disk shape of a unit of initial work.
///
/// `inputs` carry `TypedObjectRef`s — a contract id plus an immutable,
/// content-addressed object reference — so the exact bytes a worker will read
/// are pinned by the submitter, not discovered later.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkFile {
    /// The world the system is deployed in.
    pub world_id: String,
    /// The *installation* id — the `system` declaration's name, which is the
    /// runner plan's binding id. Not the component release id.
    pub system_id: String,
    pub execution_id: String,
    pub trace_id: String,
    pub idempotency_key: String,
    #[serde(default)]
    pub scope: WorkScope,
    #[serde(default)]
    pub deadline_unix_ms: Option<u64>,
    #[serde(default)]
    pub inputs: Vec<TypedObjectRef>,
    /// For a transform-service system: the transform id to run. Valled pins
    /// the active revision's digest; the file never names a revision.
    #[serde(default)]
    pub transform_id: Option<String>,
}

/// Tenant scoping for the execution, in the friendlier shape a human writes.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case", tag = "visibility")]
pub enum WorkScope {
    #[default]
    Public,
    Private {
        tenant_id: String,
        cell_id: String,
        authorization_revision: u64,
    },
}

impl WorkScope {
    fn resolve(&self) -> anyhow::Result<DataScope> {
        match self {
            Self::Public => Ok(DataScope::Public),
            Self::Private {
                tenant_id,
                cell_id,
                authorization_revision,
            } => Ok(DataScope::Private {
                tenant: Arc::new(TenantContext::authenticated(
                    TenantId::authenticated(tenant_id)?,
                    cell_id,
                    *authorization_revision,
                )?),
            }),
        }
    }
}

impl WorkFile {
    pub fn into_request(self) -> anyhow::Result<ScheduleRequest> {
        anyhow::ensure!(
            !self.idempotency_key.trim().is_empty(),
            "work file has an empty idempotency key"
        );
        Ok(ScheduleRequest {
            execution: ExecutionContext {
                execution_id: self.execution_id,
                trace_id: self.trace_id,
                scope: self.scope.resolve()?,
                deadline_unix_ms: self.deadline_unix_ms,
            },
            world_id: self.world_id,
            system_id: self.system_id,
            inputs: self.inputs,
            idempotency_key: self.idempotency_key,
            transform_id: self.transform_id,
        })
    }
}

/// The stable JSON printed by `valled schedule`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScheduleReport {
    pub dispatch_id: uuid::Uuid,
    pub subject: String,
    pub world_id: String,
    pub binding_id: String,
    pub job_id: String,
    /// The execution this dispatch belongs to. A replayed idempotency key
    /// returns the original dispatch, so these may differ from the work file.
    pub execution_id: String,
    pub trace_id: String,
    pub inputs: usize,
    /// The exact revision a transform job was pinned to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform: Option<valle_core::services::TransformRef>,
}

pub fn load_work(path: &Path) -> anyhow::Result<WorkFile> {
    let bytes = std::fs::read(path)
        .with_context(|| format!("could not read work file {}", path.display()))?;
    anyhow::ensure!(!bytes.is_empty(), "work file {} is empty", path.display());
    anyhow::ensure!(
        bytes.len() <= MAX_WORK_BYTES,
        "work file {} is {} bytes; the limit is {MAX_WORK_BYTES} bytes",
        path.display(),
        bytes.len()
    );
    serde_json::from_slice(&bytes)
        .with_context(|| format!("work file {} is not a valid work document", path.display()))
}

pub async fn run(args: &ScheduleArgs) -> anyhow::Result<()> {
    let request = load_work(&args.file)?.into_request()?;
    let world_id = request.world_id.clone();
    let repository: PostgresRepository = super::connect(&args.database_url).await?;
    let mut control = ControlPlane::new(Arc::new(repository));

    if let Ok(client) = async_nats::connect(&args.nats_url).await {
        let js = async_nats::jetstream::new(client);
        control = control.with_readiness(Arc::new(
            crate::service::workflow::NatsWorkflowReadiness::new(js),
        ));
    }

    let dispatch = control.schedule(request).await?;

    println!(
        "{}",
        serde_json::to_string_pretty(&ScheduleReport {
            dispatch_id: dispatch.dispatch_id,
            subject: dispatch.subject.clone(),
            world_id,
            binding_id: dispatch.envelope.job.binding_id.clone(),
            job_id: dispatch.envelope.job.id.clone(),
            execution_id: dispatch.envelope.job.execution.execution_id.clone(),
            trace_id: dispatch.envelope.job.execution.trace_id.clone(),
            inputs: dispatch.envelope.job.inputs.len(),
            transform: dispatch
                .envelope
                .job
                .native_service
                .as_ref()
                .and_then(|target| target.transform.clone()),
        })?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_work_file_needs_no_scope_block() -> anyhow::Result<()> {
        let file: WorkFile = serde_json::from_str(
            r#"{
                "world_id": "csv-transform",
                "system_id": "csv-to-json",
                "execution_id": "execution-1",
                "trace_id": "trace-1",
                "idempotency_key": "demo-1"
            }"#,
        )?;
        let request = file.into_request()?;
        assert_eq!(request.execution.scope, DataScope::Public);
        assert!(request.inputs.is_empty());
        Ok(())
    }

    #[test]
    fn a_private_work_file_carries_its_tenant() -> anyhow::Result<()> {
        let file: WorkFile = serde_json::from_str(
            r#"{
                "world_id": "sec-research",
                "system_id": "extract-10k",
                "execution_id": "execution-2",
                "trace_id": "trace-2",
                "idempotency_key": "demo-2",
                "scope": {
                    "visibility": "private",
                    "tenant_id": "acme",
                    "cell_id": "cell-1",
                    "authorization_revision": 7
                }
            }"#,
        )?;
        let request = file.into_request()?;
        match &request.execution.scope {
            DataScope::Private { tenant } => {
                assert_eq!(tenant.tenant_id().as_str(), "acme");
                assert_eq!(tenant.cell_id(), "cell-1");
                assert_eq!(tenant.authorization_revision(), 7);
            }
            DataScope::Public => panic!("scope must be private"),
        }
        Ok(())
    }

    #[test]
    fn an_empty_idempotency_key_is_rejected() -> anyhow::Result<()> {
        let file: WorkFile = serde_json::from_str(
            r#"{
                "world_id": "w",
                "system_id": "s",
                "execution_id": "e",
                "trace_id": "t",
                "idempotency_key": "   "
            }"#,
        )?;
        assert!(file.into_request().is_err());
        Ok(())
    }

    #[test]
    fn unknown_work_file_fields_are_rejected() {
        // A typo'd field must not silently schedule something other than what
        // the operator wrote.
        let parsed = serde_json::from_str::<WorkFile>(
            r#"{
                "world_id": "w",
                "system_id": "s",
                "execution_id": "e",
                "trace_id": "t",
                "idempotency_key": "k",
                "capabilities": ["http-approved-source"]
            }"#,
        );
        assert!(parsed.is_err());
    }
}

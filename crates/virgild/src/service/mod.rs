pub mod aux;

use std::sync::Arc;

use chrono::Utc;
use uuid::Uuid;
use virgil_core::jobs::{ResolvedJob, ResolvedPipeline, ResolvedStage};

use crate::{
    data::pgsql::postgres::PostgresRepository,
    proto::{
        domain::{ComponentRelease, DispatchJob, ScheduleRequest},
        error::ControlPlaneError,
    },
    service::aux::{validate_release, validate_subject_segment},
};

pub struct ControlPlane {
    repository: Arc<PostgresRepository>,
}

impl ControlPlane {
    pub fn new(repository: Arc<PostgresRepository>) -> Self {
        Self { repository }
    }

    pub async fn register_release(
        &self,
        release: &ComponentRelease,
    ) -> Result<(), ControlPlaneError> {
        validate_release(release)?;
        self.repository.register_release(release).await
    }

    pub async fn activate_release(
        &self,
        component_id: &str,
        version: &str,
    ) -> Result<(), ControlPlaneError> {
        self.repository
            .activate_release(component_id, version)
            .await
    }

    pub async fn schedule(
        &self,
        request: ScheduleRequest,
    ) -> Result<DispatchJob, ControlPlaneError> {
        validate_subject_segment("subsystem", &request.subsystem)?;
        let release = self
            .repository
            .resolve_release(&request.component_id, request.version.as_deref())
            .await?;
        if release.component_id != release.descriptor.component_id.as_str()
            || release.version != release.descriptor.version.as_str()
        {
            return Err(ControlPlaneError::Invalid(
                "release identity does not match its component descriptor".to_owned(),
            ));
        }
        if !release
            .descriptor
            .required_capabilities
            .is_subset(&request.capabilities)
        {
            return Err(ControlPlaneError::Invalid(
                "release requires a capability not granted by the subsystem".to_owned(),
            ));
        }
        let dispatch_id = Uuid::now_v7();
        let resolved = ResolvedJob {
            schema_version: 1,
            id: dispatch_id.to_string(),
            idempotency_key: request.idempotency_key,
            execution: request.execution,
            pipeline: ResolvedPipeline {
                stages: vec![ResolvedStage {
                    id: request.stage_id,
                    descriptor_ref: release.descriptor_ref,
                    descriptor: release.descriptor,
                    capabilities: request.capabilities,
                    limits: request.limits,
                }],
            },
            inputs: request.inputs,
            attempt: 0,
        };
        resolved
            .validate()
            .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
        let job = DispatchJob {
            dispatch_id,
            subsystem: request.subsystem,
            resolved,
            created_at: Utc::now(),
        };
        self.repository.enqueue_job(&job).await?;
        Ok(job)
    }
}

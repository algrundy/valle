use std::sync::Arc;

use chrono::Utc;
use uuid::Uuid;
use virgil_core::jobs::{ResolvedJob, ResolvedPipeline, ResolvedStage};

use crate::{
    ComponentRelease, ControlPlaneError, ControlPlaneRepository, DispatchJob, ScheduleRequest,
};

pub struct ControlPlane {
    repository: Arc<dyn ControlPlaneRepository>,
}

impl ControlPlane {
    pub fn new(repository: Arc<dyn ControlPlaneRepository>) -> Self {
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

fn validate_release(release: &ComponentRelease) -> Result<(), ControlPlaneError> {
    validate_release_label("component ID", &release.component_id)?;
    validate_release_label("version", &release.version)?;
    if release.component_id != release.descriptor.component_id.as_str()
        || release.version != release.descriptor.version.as_str()
    {
        return Err(ControlPlaneError::Invalid(
            "release identity does not match its descriptor".to_owned(),
        ));
    }
    release
        .descriptor_ref
        .validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
    release
        .descriptor
        .validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
    Ok(())
}

fn validate_release_label(label: &str, value: &str) -> Result<(), ControlPlaneError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(ControlPlaneError::Invalid(format!(
            "{label} is unsafe for catalog storage"
        )));
    }
    Ok(())
}

fn validate_subject_segment(label: &str, value: &str) -> Result<(), ControlPlaneError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(ControlPlaneError::Invalid(format!(
            "{label} is unsafe for routing"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use virgil_core::{
        components::{AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId},
        objects::{ContentDigest, ObjectRef, SignedObjectRef},
    };

    fn object(key: &str, media_type: &str) -> ObjectRef {
        ObjectRef::immutable(
            "primary",
            "virgil-components",
            key,
            ContentDigest::blake3("a".repeat(64)).unwrap(),
            1024,
            media_type,
        )
        .unwrap()
    }

    fn release() -> ComponentRelease {
        let artifact = object(
            "components/blake3/component.wasm",
            "application/wasm+component",
        );
        ComponentRelease {
            component_id: "virgil.csv-to-json".to_owned(),
            version: "0.1.0".to_owned(),
            descriptor_ref: SignedObjectRef {
                payload_kind: "component_descriptor".into(),
                schema_version: 1,
                object: object("descriptors/blake3/descriptor.json", "application/json"),
                signing_key_id: "development".into(),
                signature: vec![1],
            },
            descriptor: ComponentDescriptor {
                component_id: ComponentId::declared("virgil.csv-to-json").unwrap(),
                version: ComponentVersion::declared("0.1.0").unwrap(),
                abi: AbiVersion::declared("virgil:vact-demo@0.1.0").unwrap(),
                artifact,
                accepts: BTreeSet::from([ContractId::declared("document.csv").unwrap()]),
                emits: BTreeSet::from([ContractId::declared("records.csv.json").unwrap()]),
                required_capabilities: BTreeSet::new(),
                default_limits: None,
            },
        }
    }

    #[test]
    fn accepts_vact_component_identity() {
        assert!(validate_release(&release()).is_ok());
    }

    #[test]
    fn rejects_subject_injection() {
        assert!(validate_subject_segment("subsystem", "extract.*").is_err());
        assert!(validate_subject_segment("subsystem", "extract.worker").is_err());
    }

    #[test]
    fn rejects_release_identity_mismatch() {
        let mut release = release();
        release.version = "0.2.0".to_owned();
        assert!(validate_release(&release).is_err());
    }
}

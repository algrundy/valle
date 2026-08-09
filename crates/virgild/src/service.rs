use std::sync::Arc;

use chrono::Utc;
use uuid::Uuid;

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
        let job = DispatchJob {
            job_id: Uuid::now_v7(),
            execution_id: request.execution_id,
            scope: request.scope,
            subsystem: request.subsystem,
            component: release.artifact,
            component_id: release.component_id,
            component_version: release.version,
            inputs: request.inputs,
            configuration: request.configuration,
            attempt: 0,
            created_at: Utc::now(),
        };
        self.repository.enqueue_job(&job).await?;
        Ok(job)
    }
}

fn validate_release(release: &ComponentRelease) -> Result<(), ControlPlaneError> {
    validate_release_label("component ID", &release.component_id)?;
    validate_release_label("version", &release.version)?;
    if release.artifact.digest.algorithm != "blake3" {
        return Err(ControlPlaneError::Invalid(
            "component digest must use BLAKE3".to_owned(),
        ));
    }
    if release.artifact.digest.value.len() != 64
        || !release
            .artifact
            .digest
            .value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(ControlPlaneError::Invalid(
            "component digest is malformed".to_owned(),
        ));
    }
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
    use crate::{ContentDigest, SignedArtifactRef};

    fn release() -> ComponentRelease {
        ComponentRelease {
            component_id: "virgil.csv-to-json".to_owned(),
            version: "0.1.0".to_owned(),
            abi: "virgil:vact@1.0.0".to_owned(),
            artifact: SignedArtifactRef {
                bucket: "virgil-components".to_owned(),
                key: "objects/blake3/component.wasm".to_owned(),
                digest: ContentDigest {
                    algorithm: "blake3".to_owned(),
                    value: "a".repeat(64),
                },
                size_bytes: 1024,
                signing_key_id: None,
                signature: Vec::new(),
            },
            input_contracts: vec!["document.csv".to_owned()],
            output_contracts: vec!["records.csv.json".to_owned()],
            capabilities: Vec::new(),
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
    fn rejects_malformed_release_digest() {
        let mut release = release();
        release.artifact.digest.value = "not-a-digest".to_owned();
        assert!(validate_release(&release).is_err());
    }
}

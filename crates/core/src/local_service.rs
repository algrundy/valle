//! Explicit development-only process contract. Local binaries are content-pinned
//! artifacts, not OCI images or registered production releases.
use crate::{
    components::{ComponentId, ComponentVersion, ContractId},
    objects::ContentDigest,
    services::{ServiceHttpEndpoint, ServiceStartup},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalServiceArtifact {
    pub schema_version: u32,
    pub service_id: ComponentId,
    pub version: ComponentVersion,
    pub executable: PathBuf,
    pub digest: ContentDigest,
    pub arguments: Vec<String>,
    pub http: ServiceHttpEndpoint,
    pub accepts: BTreeSet<ContractId>,
    pub emits: BTreeSet<ContractId>,
}
impl LocalServiceArtifact {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.schema_version == 1,
            "unsupported local artifact schema"
        );
        anyhow::ensure!(
            self.executable.is_absolute(),
            "local executable must be absolute"
        );
        anyhow::ensure!(
            self.digest.algorithm() == crate::objects::DigestAlgorithm::Blake3,
            "local executable digest must use blake3"
        );
        ServiceStartup {
            executable: self.executable.to_string_lossy().into_owned(),
            arguments: self.arguments.clone(),
        }
        .validate()?;
        self.http.validate()
    }
    pub fn verify(&self, bytes: &[u8]) -> anyhow::Result<()> {
        self.validate()?;
        anyhow::ensure!(
            blake3::hash(bytes).to_hex().as_str() == self.digest.hex(),
            "local executable digest mismatch"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalServiceLaunch {
    pub deployment_id: Uuid,
    pub service_id: String,
    pub artifact: LocalServiceArtifact,
    pub configuration: PathBuf,
    pub resources: PathBuf,
    pub socket: PathBuf,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalServiceStatus {
    pub deployment_id: Uuid,
    pub service_id: String,
    pub supervisor_pid: u32,
    pub child_pid: Option<u32>,
    pub state: String,
    pub ready: bool,
    pub reason: Option<String>,
}

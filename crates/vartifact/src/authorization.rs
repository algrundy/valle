use async_trait::async_trait;

use crate::{ArtifactError, ArtifactReference};

#[async_trait]
pub trait ArtifactAuthorizer: Send + Sync {
    async fn authorize(&self, reference: &ArtifactReference) -> Result<(), ArtifactError>;
}

/// Explicit development escape hatch for the unsigned Vact proof.
///
/// Production workers should inject the Felix/signature-backed implementation.
#[derive(Debug, Default)]
pub struct DevelopmentAllowUnsigned;

#[async_trait]
impl ArtifactAuthorizer for DevelopmentAllowUnsigned {
    async fn authorize(&self, _reference: &ArtifactReference) -> Result<(), ArtifactError> {
        Ok(())
    }
}

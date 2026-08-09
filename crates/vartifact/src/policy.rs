use std::collections::BTreeSet;

use crate::{ArtifactError, ArtifactReference};

#[derive(Debug, Clone)]
pub struct ArtifactPolicy {
    allowed_buckets: BTreeSet<String>,
    maximum_size_bytes: u64,
}

impl ArtifactPolicy {
    pub fn new(
        allowed_buckets: impl IntoIterator<Item = String>,
        maximum_size_bytes: u64,
    ) -> Result<Self, ArtifactError> {
        let allowed_buckets = allowed_buckets.into_iter().collect::<BTreeSet<_>>();
        if allowed_buckets.is_empty() {
            return Err(ArtifactError::Policy(
                "at least one artifact bucket must be allowed".to_owned(),
            ));
        }
        if maximum_size_bytes == 0 {
            return Err(ArtifactError::Policy(
                "maximum artifact size must be greater than zero".to_owned(),
            ));
        }
        Ok(Self {
            allowed_buckets,
            maximum_size_bytes,
        })
    }

    pub fn validate(&self, reference: &ArtifactReference) -> Result<(), ArtifactError> {
        if !self.allowed_buckets.contains(&reference.bucket) {
            return Err(ArtifactError::Policy(format!(
                "bucket {} is not allowed",
                reference.bucket
            )));
        }
        if reference.size_bytes > self.maximum_size_bytes {
            return Err(ArtifactError::TooLarge {
                maximum_bytes: self.maximum_size_bytes,
            });
        }
        if reference.digest.algorithm != "blake3" {
            return Err(ArtifactError::UnsupportedDigest(
                reference.digest.algorithm.clone(),
            ));
        }
        validate_blake3(&reference.digest.value)?;
        validate_key(&reference.key)?;
        Ok(())
    }

    pub(crate) fn maximum_size_bytes(&self) -> u64 {
        self.maximum_size_bytes
    }
}

fn validate_blake3(value: &str) -> Result<(), ArtifactError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(ArtifactError::InvalidDigest(value.to_owned()));
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), ArtifactError> {
    if key.is_empty()
        || key.starts_with('/')
        || key.split('/').any(|segment| {
            segment.is_empty() || segment == "." || segment == ".." || segment.contains('\\')
        })
    {
        return Err(ArtifactError::Policy("unsafe object key".to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContentDigest;

    fn reference(key: &str) -> ArtifactReference {
        ArtifactReference {
            bucket: "components".to_owned(),
            key: key.to_owned(),
            digest: ContentDigest {
                algorithm: "blake3".to_owned(),
                value: "a".repeat(64),
            },
            size_bytes: 12,
            authorization: Vec::new(),
        }
    }

    #[test]
    fn rejects_traversal_and_unapproved_buckets() -> Result<(), ArtifactError> {
        let policy = ArtifactPolicy::new(["components".to_owned()], 1024)?;
        assert!(policy.validate(&reference("../escape.wasm")).is_err());
        let mut wrong_bucket = reference("objects/component.wasm");
        wrong_bucket.bucket = "tenant-documents".to_owned();
        assert!(policy.validate(&wrong_bucket).is_err());
        Ok(())
    }
}

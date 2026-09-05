use serde::{Deserialize, Serialize};

const DIGEST_HEX_LENGTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestAlgorithm {
    Blake3,
    Sha256,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "ContentDigestWire")]
pub struct ContentDigest {
    algorithm: DigestAlgorithm,
    hex: String,
}

#[derive(Deserialize)]
struct ContentDigestWire {
    algorithm: DigestAlgorithm,
    hex: String,
}

impl TryFrom<ContentDigestWire> for ContentDigest {
    type Error = String;

    fn try_from(value: ContentDigestWire) -> Result<Self, Self::Error> {
        Self::new(value.algorithm, value.hex).map_err(|error| error.to_string())
    }
}

impl ContentDigest {
    pub fn blake3(hex: impl Into<String>) -> anyhow::Result<Self> {
        Self::new(DigestAlgorithm::Blake3, hex.into())
    }

    pub fn sha256(hex: impl Into<String>) -> anyhow::Result<Self> {
        Self::new(DigestAlgorithm::Sha256, hex.into())
    }

    pub fn new(algorithm: DigestAlgorithm, hex: String) -> anyhow::Result<Self> {
        let hex = hex.to_ascii_lowercase();
        anyhow::ensure!(
            hex.len() == DIGEST_HEX_LENGTH,
            "digest must contain 64 hexadecimal characters"
        );
        anyhow::ensure!(
            hex.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "digest contains a non-hexadecimal character"
        );
        Ok(Self { algorithm, hex })
    }

    pub fn algorithm(&self) -> DigestAlgorithm {
        self.algorithm
    }

    pub fn hex(&self) -> &str {
        &self.hex
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "ObjectRefWire")]
pub struct ObjectRef {
    store_id: String,
    bucket: String,
    object_key: String,
    digest: ContentDigest,
    size_bytes: u64,
    media_type: String,
}

#[derive(Deserialize)]
struct ObjectRefWire {
    store_id: String,
    bucket: String,
    object_key: String,
    digest: ContentDigest,
    size_bytes: u64,
    media_type: String,
}

impl TryFrom<ObjectRefWire> for ObjectRef {
    type Error = String;

    fn try_from(value: ObjectRefWire) -> Result<Self, Self::Error> {
        Self::immutable(
            value.store_id,
            value.bucket,
            value.object_key,
            value.digest,
            value.size_bytes,
            value.media_type,
        )
        .map_err(|error| error.to_string())
    }
}

impl ObjectRef {
    pub fn immutable(
        store_id: impl Into<String>,
        bucket: impl Into<String>,
        object_key: impl Into<String>,
        digest: ContentDigest,
        size_bytes: u64,
        media_type: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let reference = Self {
            store_id: store_id.into(),
            bucket: bucket.into(),
            object_key: object_key.into(),
            digest,
            size_bytes,
            media_type: media_type.into(),
        };
        reference.validate()?;
        Ok(reference)
    }

    fn validate(&self) -> anyhow::Result<()> {
        validate_token("object store id", &self.store_id)?;
        validate_token("bucket", &self.bucket)?;
        anyhow::ensure!(
            !self.object_key.starts_with('/'),
            "object key must be relative"
        );
        anyhow::ensure!(
            !self.object_key.contains("\\") && !self.object_key.contains("://"),
            "object key is unsafe"
        );
        anyhow::ensure!(
            !self
                .object_key
                .split('/')
                .any(|part| matches!(part, "" | "." | "..")),
            "object key contains an unsafe path segment"
        );
        anyhow::ensure!(!self.media_type.trim().is_empty(), "media type is empty");
        anyhow::ensure!(
            !self.media_type.chars().any(char::is_whitespace),
            "media type contains whitespace"
        );
        Ok(())
    }

    pub fn store_id(&self) -> &str {
        &self.store_id
    }
    pub fn bucket(&self) -> &str {
        &self.bucket
    }
    pub fn object_key(&self) -> &str {
        &self.object_key
    }
    pub fn digest(&self) -> &ContentDigest {
        &self.digest
    }
    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }
    pub fn media_type(&self) -> &str {
        &self.media_type
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedObjectRef {
    pub payload_kind: String,
    pub schema_version: u32,
    pub object: ObjectRef,
    pub signing_key_id: String,
    pub signature: Vec<u8>,
}

impl SignedObjectRef {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_token("payload kind", &self.payload_kind)?;
        validate_token("signing key id", &self.signing_key_id)?;
        anyhow::ensure!(
            self.schema_version > 0,
            "signed object schema version must be positive"
        );
        anyhow::ensure!(!self.signature.is_empty(), "signature is empty");
        Ok(())
    }
}

pub(crate) fn validate_token(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':')),
        "{label} contains an unsupported character"
    );
    Ok(())
}

use serde::{Deserialize, Serialize};

const SHA256_HEX_LENGTH: usize = 64;
const SIGNING_DOMAIN: &[u8] = b"virgil.signed-object-ref.v1\0";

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
        match value.algorithm {
            DigestAlgorithm::Blake3 => Self::blake3(value.hex),
            DigestAlgorithm::Sha256 => Self::sha256(value.hex),
        }
        .map_err(|error| error.to_string())
    }
}

impl ContentDigest {
    pub fn blake3(hex: impl Into<String>) -> anyhow::Result<Self> {
        Self::validated(DigestAlgorithm::Blake3, hex.into())
    }

    pub fn sha256(hex: impl Into<String>) -> anyhow::Result<Self> {
        Self::validated(DigestAlgorithm::Sha256, hex.into())
    }

    fn validated(algorithm: DigestAlgorithm, hex: String) -> anyhow::Result<Self> {
        let hex = hex.to_ascii_lowercase();
        anyhow::ensure!(
            hex.len() == SHA256_HEX_LENGTH,
            "digest must contain 64 hexadecimal characters"
        );
        anyhow::ensure!(
            hex.bytes().all(|value| value.is_ascii_hexdigit()),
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
        anyhow::ensure!(!self.object_key.trim().is_empty(), "object key is empty");
        anyhow::ensure!(
            !self.object_key.starts_with('/'),
            "object key must be relative"
        );
        anyhow::ensure!(
            !self.object_key.contains('\\'),
            "object key must use forward slashes"
        );
        anyhow::ensure!(
            !self.object_key.contains("://"),
            "object key must not be a URL"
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

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SigningKeyId(String);

impl SigningKeyId {
    pub fn from_trust_store(value: impl Into<String>) -> anyhow::Result<Self> {
        let value = value.into();
        validate_token("signing key id", &value)?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for SigningKeyId {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::from_trust_store(value).map_err(|error| error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureAlgorithm {
    Ed25519,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "SignedObjectRefWire")]
pub struct SignedObjectRef {
    payload_kind: String,
    schema_version: u32,
    object: ObjectRef,
    signing_key_id: SigningKeyId,
    signature_algorithm: SignatureAlgorithm,
    signature: Vec<u8>,
}

#[derive(Deserialize)]
struct SignedObjectRefWire {
    payload_kind: String,
    schema_version: u32,
    object: ObjectRef,
    signing_key_id: SigningKeyId,
    signature_algorithm: SignatureAlgorithm,
    signature: Vec<u8>,
}

impl TryFrom<SignedObjectRefWire> for SignedObjectRef {
    type Error = String;
    fn try_from(value: SignedObjectRefWire) -> Result<Self, Self::Error> {
        Self::from_verified_metadata(
            value.payload_kind,
            value.schema_version,
            value.object,
            value.signing_key_id,
            value.signature_algorithm,
            value.signature,
        )
        .map_err(|error| error.to_string())
    }
}

impl SignedObjectRef {
    pub fn from_verified_metadata(
        payload_kind: impl Into<String>,
        schema_version: u32,
        object: ObjectRef,
        signing_key_id: SigningKeyId,
        signature_algorithm: SignatureAlgorithm,
        signature: Vec<u8>,
    ) -> anyhow::Result<Self> {
        let signed = Self {
            payload_kind: payload_kind.into(),
            schema_version,
            object,
            signing_key_id,
            signature_algorithm,
            signature,
        };
        signed.validate()?;
        Ok(signed)
    }

    fn validate(&self) -> anyhow::Result<()> {
        validate_token("payload kind", &self.payload_kind)?;
        anyhow::ensure!(
            self.schema_version > 0,
            "signed object schema version must be positive"
        );
        anyhow::ensure!(!self.signature.is_empty(), "signature is empty");
        Ok(())
    }

    /// Stable, length-delimited bytes covered by the detached signature.
    /// The signature itself is deliberately excluded.
    pub fn signing_payload(&self) -> anyhow::Result<Vec<u8>> {
        let mut bytes = SIGNING_DOMAIN.to_vec();
        append_string(&mut bytes, &self.payload_kind)?;
        bytes.extend_from_slice(&self.schema_version.to_be_bytes());
        append_string(&mut bytes, self.object.store_id())?;
        append_string(&mut bytes, self.object.bucket())?;
        append_string(&mut bytes, self.object.object_key())?;
        bytes.push(match self.object.digest().algorithm() {
            DigestAlgorithm::Blake3 => 1,
            DigestAlgorithm::Sha256 => 2,
        });
        append_string(&mut bytes, self.object.digest().hex())?;
        bytes.extend_from_slice(&self.object.size_bytes().to_be_bytes());
        append_string(&mut bytes, self.object.media_type())?;
        append_string(&mut bytes, self.signing_key_id.as_str())?;
        bytes.push(match self.signature_algorithm {
            SignatureAlgorithm::Ed25519 => 1,
        });
        Ok(bytes)
    }

    pub fn payload_kind(&self) -> &str {
        &self.payload_kind
    }
    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }
    pub fn object(&self) -> &ObjectRef {
        &self.object
    }
    pub fn signing_key_id(&self) -> &SigningKeyId {
        &self.signing_key_id
    }
    pub fn signature_algorithm(&self) -> SignatureAlgorithm {
        self.signature_algorithm
    }
    pub fn signature(&self) -> &[u8] {
        &self.signature
    }
}

fn validate_token(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')),
        "{label} contains an unsupported character"
    );
    Ok(())
}

fn append_string(bytes: &mut Vec<u8>, value: &str) -> anyhow::Result<()> {
    let length = u32::try_from(value.len())
        .map_err(|_| anyhow::anyhow!("signed field exceeds the wire-format length limit"))?;
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(value.as_bytes());
    Ok(())
}

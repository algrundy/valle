//! Validation of a rendered service configuration against the JSON Schema a
//! native-service descriptor pins.
//!
//! VAPI uses this to report a problem while a person is still editing, and
//! Valled uses it again as the authoritative gate before anything is staged.
//! Both callers must first fetch the schema bytes named by
//! `NativeServiceDescriptor::configuration_schema`; [`ConfigurationSchema`]
//! refuses bytes whose size or digest differ from that reference, so a
//! replaced or truncated schema fails closed rather than validating nothing.

use sha2::Digest as _;

use crate::objects::{DigestAlgorithm, ObjectRef};

pub const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";
const MAXIMUM_SCHEMA_BYTES: u64 = 1024 * 1024;
const MAXIMUM_REPORTED_VIOLATIONS: usize = 32;

/// One reason a configuration document does not satisfy its schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaViolation {
    /// JSON Pointer into the validated document, e.g.
    /// `/bindings/hackrf_lab/sample_rates_hz/0`. Empty for the root.
    pub instance_path: String,
    pub message: String,
}

impl std::fmt::Display for SchemaViolation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let path = if self.instance_path.is_empty() {
            "/"
        } else {
            &self.instance_path
        };
        write!(formatter, "{path}: {}", self.message)
    }
}

/// A compiled Draft 2020-12 validator whose bytes were checked against the
/// descriptor's pinned reference.
pub struct ConfigurationSchema {
    validator: jsonschema::Validator,
}

impl std::fmt::Debug for ConfigurationSchema {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ConfigurationSchema").finish_non_exhaustive()
    }
}

impl ConfigurationSchema {
    /// Verifies `bytes` against `reference` and compiles them. External
    /// `$ref`s cannot resolve: the validator is built without any retriever.
    pub fn from_pinned_bytes(reference: &ObjectRef, bytes: &[u8]) -> anyhow::Result<Self> {
        anyhow::ensure!(
            bytes.len() as u64 == reference.size_bytes(),
            "configuration schema `{}` is {} bytes, but its reference pins {}",
            reference.object_key(),
            bytes.len(),
            reference.size_bytes()
        );
        anyhow::ensure!(
            reference.size_bytes() <= MAXIMUM_SCHEMA_BYTES,
            "configuration schema `{}` exceeds {MAXIMUM_SCHEMA_BYTES} bytes",
            reference.object_key()
        );
        let actual = match reference.digest().algorithm() {
            DigestAlgorithm::Blake3 => blake3::hash(bytes).to_hex().to_string(),
            DigestAlgorithm::Sha256 => hex(&sha2::Sha256::digest(bytes)),
        };
        anyhow::ensure!(
            actual == reference.digest().hex(),
            "configuration schema `{}` does not match its pinned digest",
            reference.object_key()
        );
        let schema: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|error| anyhow::anyhow!("configuration schema is not JSON: {error}"))?;
        Self::compile(&schema)
    }

    /// Compiles an already-trusted schema document (tests and fixtures).
    pub fn compile(schema: &serde_json::Value) -> anyhow::Result<Self> {
        anyhow::ensure!(
            schema.get("$schema").and_then(serde_json::Value::as_str) == Some(DRAFT_2020_12),
            "configuration schema must declare `$schema: {DRAFT_2020_12}`"
        );
        let validator = jsonschema::draft202012::options()
            .should_validate_formats(true)
            .build(schema)
            .map_err(|error| anyhow::anyhow!("configuration schema does not compile: {error}"))?;
        Ok(Self { validator })
    }

    /// Every violation, bounded so a pathological document cannot produce an
    /// unbounded report.
    pub fn violations(&self, document: &serde_json::Value) -> Vec<SchemaViolation> {
        self.validator
            .iter_errors(document)
            .take(MAXIMUM_REPORTED_VIOLATIONS)
            .map(|error| SchemaViolation {
                instance_path: error.instance_path().to_string(),
                message: error.to_string(),
            })
            .collect()
    }

    pub fn validate(&self, document: &serde_json::Value) -> anyhow::Result<()> {
        let violations = self.violations(document);
        anyhow::ensure!(
            violations.is_empty(),
            "configuration does not satisfy its schema: {}",
            violations
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ")
        );
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::objects::ContentDigest;

    fn schema() -> serde_json::Value {
        json!({
            "$schema": DRAFT_2020_12,
            "type": "object",
            "required": ["bindings"],
            "additionalProperties": false,
            "properties": {
                "bindings": {
                    "type": "object",
                    "additionalProperties": {
                        "type": "object",
                        "properties": {"sample_rates_hz": {"type": "array", "items": {"type": "number", "minimum": 1000}}}
                    }
                }
            }
        })
    }

    fn pinned(bytes: &[u8]) -> ObjectRef {
        ObjectRef::immutable(
            "primary",
            "valle-components",
            "schemas/test.json",
            ContentDigest::blake3(blake3::hash(bytes).to_hex().to_string()).unwrap(),
            bytes.len() as u64,
            "application/schema+json",
        )
        .unwrap()
    }

    #[test]
    fn violations_are_reported_with_document_paths() {
        let schema = ConfigurationSchema::compile(&schema()).unwrap();
        schema
            .validate(&json!({"bindings": {"lab": {"sample_rates_hz": [2048000, 2.5e6]}}}))
            .unwrap();
        let violations =
            schema.violations(&json!({"bindings": {"lab": {"sample_rates_hz": [12]}}, "x": 1}));
        let paths: Vec<_> = violations.iter().map(|v| v.instance_path.as_str()).collect();
        assert!(paths.contains(&"/bindings/lab/sample_rates_hz/0"), "{violations:?}");
        assert!(paths.contains(&""), "{violations:?}");
    }

    #[test]
    fn bytes_must_match_the_pinned_reference() {
        let bytes = serde_json::to_vec(&schema()).unwrap();
        let reference = pinned(&bytes);
        ConfigurationSchema::from_pinned_bytes(&reference, &bytes).unwrap();

        let mut tampered = bytes.clone();
        let last = tampered.len() - 2;
        tampered[last] = b' ';
        let error = ConfigurationSchema::from_pinned_bytes(&reference, &tampered).unwrap_err();
        assert!(error.to_string().contains("digest"), "{error}");

        let error = ConfigurationSchema::from_pinned_bytes(&reference, &bytes[1..]).unwrap_err();
        assert!(error.to_string().contains("bytes"), "{error}");
    }

    #[test]
    fn remote_references_and_other_drafts_are_refused() {
        let remote = json!({"$schema": DRAFT_2020_12, "$ref": "https://example.invalid/schema.json"});
        assert!(ConfigurationSchema::compile(&remote).is_err());
        let older = json!({"$schema": "http://json-schema.org/draft-07/schema#"});
        assert!(ConfigurationSchema::compile(&older).is_err());
    }
}

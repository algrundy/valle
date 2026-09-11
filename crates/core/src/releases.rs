use serde::{Deserialize, Serialize};

use crate::{
    components::ComponentDescriptor,
    objects::{ObjectRef, SignedObjectRef, validate_token},
};

pub const COMPONENT_DESCRIPTOR_PAYLOAD_KIND: &str = "component_descriptor";
pub const COMPONENT_DESCRIPTOR_SCHEMA_VERSION: u32 = 3;

/// An immutable, signed Vact component release.
///
/// The embedded descriptor supports authorization and contract resolution,
/// while `descriptor_ref` identifies the exact signed descriptor artifact
/// workers must retrieve and verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentRelease {
    pub component_id: String,
    pub version: String,
    pub descriptor_ref: SignedObjectRef,
    pub descriptor: ComponentDescriptor,
}

impl ComponentRelease {
    pub fn validate(&self) -> anyhow::Result<()> {
        validate_token("component release id", &self.component_id)?;
        validate_token("component release version", &self.version)?;

        anyhow::ensure!(
            self.component_id == self.descriptor.component_id.as_str(),
            "release component id does not match its descriptor"
        );

        anyhow::ensure!(
            self.version == self.descriptor.version.as_str(),
            "release version does not match its descriptor"
        );

        self.descriptor.validate()?;
        self.descriptor_ref.validate()?;

        anyhow::ensure!(
            self.descriptor_ref.payload_kind == COMPONENT_DESCRIPTOR_PAYLOAD_KIND,
            "release descriptor has unsupported payload kind `{}`",
            self.descriptor_ref.payload_kind
        );

        anyhow::ensure!(
            self.descriptor_ref.schema_version == COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
            "release descriptor has unsupported schema version `{}`",
            self.descriptor_ref.schema_version
        );

        anyhow::ensure!(
            self.descriptor_ref.object.media_type() == "application/json",
            "release descriptor must use application/json"
        );

        Ok(())
    }
}

/// Returns the canonical bytes signed by Vact and verified by Valle.
///
/// The signature intentionally excludes the `signature` field itself. It binds
/// the payload type, schema version, immutable descriptor object identity, and
/// signing key identity.
pub fn descriptor_signature_payload(reference: &SignedObjectRef) -> anyhow::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct SignaturePayload<'a> {
        payload_kind: &'a str,
        schema_version: u32,
        object: &'a ObjectRef,
        signing_key_id: &'a str,
    }

    reference.validate()?;

    Ok(serde_json::to_vec(&SignaturePayload {
        payload_kind: &reference.payload_kind,
        schema_version: reference.schema_version,
        object: &reference.object,
        signing_key_id: &reference.signing_key_id,
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        components::{
            AbiVersion, ComponentId, ComponentVersion, ContractId, WIT_CONTRACT_MEDIA_TYPE,
        },
        objects::{ContentDigest, DigestAlgorithm},
    };
    use std::collections::BTreeSet;

    fn descriptor_object() -> anyhow::Result<ObjectRef> {
        ObjectRef::immutable(
            "minio",
            "virgil-components",
            "descriptors/example/1.0.0/descriptor.json",
            ContentDigest::new(
                DigestAlgorithm::Sha256,
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            )?,
            512,
            "application/json",
        )
    }

    fn component_object() -> anyhow::Result<ObjectRef> {
        ObjectRef::immutable(
            "minio",
            "virgil-components",
            "components/example.wasm",
            ContentDigest::new(
                DigestAlgorithm::Sha256,
                "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789".to_string(),
            )?,
            4096,
            "application/wasm+component",
        )
    }

    #[test]
    fn signature_payload_is_deterministic() -> anyhow::Result<()> {
        let reference = SignedObjectRef {
            payload_kind: COMPONENT_DESCRIPTOR_PAYLOAD_KIND.to_owned(),
            schema_version: COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
            object: descriptor_object()?,
            signing_key_id: "development".to_owned(),
            signature: vec![1; 64],
        };

        assert_eq!(
            descriptor_signature_payload(&reference)?,
            descriptor_signature_payload(&reference)?
        );

        Ok(())
    }

    #[test]
    fn release_identity_must_match_descriptor() -> anyhow::Result<()> {
        let wit_contract = ObjectRef::immutable(
            "primary",
            "virgil-components",
            "contracts/blake3/ab/abcdef1234567890.wit",
            ContentDigest::blake3("a".repeat(64))?,
            2048,
            WIT_CONTRACT_MEDIA_TYPE,
        )?;
        let descriptor = ComponentDescriptor {
            component_id: ComponentId::declared("example")?,
            version: ComponentVersion::declared("1.0.0")?,
            abi: AbiVersion::declared("valle:vact@1.0.0")?,
            artifact: component_object()?,
            accepts: BTreeSet::from([ContractId::declared("valle.ecs.system-input.v1")?]),
            emits: BTreeSet::from([ContractId::declared("valle.ecs.command-buffer.v1")?]),
            required_capabilities: BTreeSet::new(),
            default_limits: None,
            wit_contract,
            catalog: crate::components::ComponentCatalog::minimal(
                "catalog/example",
                "Example",
                "Example component release.",
                crate::components::ComponentCatalogKind::Extractor,
                crate::components::ComponentExecutionMode::Job,
                "extractor",
                "documents",
                &BTreeSet::from([ContractId::declared("valle.ecs.system-input.v1")?]),
                &BTreeSet::from([ContractId::declared("valle.ecs.command-buffer.v1")?]),
            ),
        };

        let release = ComponentRelease {
            component_id: "different".to_owned(),
            version: "1.0.0".to_owned(),
            descriptor_ref: SignedObjectRef {
                payload_kind: COMPONENT_DESCRIPTOR_PAYLOAD_KIND.to_owned(),
                schema_version: COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
                object: descriptor_object()?,
                signing_key_id: "development".to_owned(),
                signature: vec![1; 64],
            },
            descriptor,
        };

        assert!(release.validate().is_err());
        Ok(())
    }
}

use std::collections::BTreeSet;

use proto::{
    component::{
        AbiVersion, ComponentContract, ComponentDescriptor, ComponentId, ComponentVersion,
        ContractId, HostCapability,
    },
    object::{ContentDigest, ObjectRef, SignatureAlgorithm, SignedObjectRef, SigningKeyId},
};

fn digest() -> anyhow::Result<ContentDigest> {
    ContentDigest::sha256("a".repeat(64))
}

fn object(media_type: &str) -> anyhow::Result<ObjectRef> {
    ObjectRef::immutable(
        "primary",
        "virgil-artifacts",
        "sha256/aa/artifact.wasm",
        digest()?,
        42,
        media_type,
    )
}

#[test]
fn content_digest_is_normalized_and_validated() -> anyhow::Result<()> {
    let digest = ContentDigest::sha256("A".repeat(64))?;
    assert_eq!(digest.hex(), "a".repeat(64));
    assert!(ContentDigest::sha256("not-a-digest").is_err());
    Ok(())
}

#[test]
fn object_reference_rejects_urls_and_traversal() -> anyhow::Result<()> {
    let url = ObjectRef::immutable(
        "primary",
        "objects",
        "https://evil.invalid/blob",
        digest()?,
        1,
        "application/wasm",
    );
    let traversal = ObjectRef::immutable(
        "primary",
        "objects",
        "safe/../secret",
        digest()?,
        1,
        "application/wasm",
    );
    assert!(url.is_err());
    assert!(traversal.is_err());
    Ok(())
}

#[test]
fn deserialization_cannot_bypass_object_validation() {
    let json = format!(
        r#"{{"store_id":"primary","bucket":"objects","object_key":"safe/../secret","digest":{{"algorithm":"sha256","hex":"{}"}},"size_bytes":1,"media_type":"application/wasm"}}"#,
        "a".repeat(64)
    );
    let decoded = serde_json::from_str::<ObjectRef>(&json);
    assert!(decoded.is_err());
}

#[test]
fn signing_payload_binds_object_metadata_and_signer() -> anyhow::Result<()> {
    let key = SigningKeyId::from_trust_store("release-2026-01")?;
    let first = SignedObjectRef::from_verified_metadata(
        "component_descriptor",
        1,
        object("application/wasm")?,
        key.clone(),
        SignatureAlgorithm::Ed25519,
        vec![1; 64],
    )?;
    let second = SignedObjectRef::from_verified_metadata(
        "component_descriptor",
        2,
        object("application/wasm")?,
        key,
        SignatureAlgorithm::Ed25519,
        vec![1; 64],
    )?;
    assert_ne!(first.signing_payload()?, second.signing_payload()?);
    Ok(())
}

#[test]
fn descriptor_rejects_non_wasm_artifacts() -> anyhow::Result<()> {
    let result = ComponentDescriptor::validated(
        ComponentId::declared("sec.decoder")?,
        ComponentVersion::declared("1.0.0")?,
        ComponentContract::DecodeDocument,
        object("application/octet-stream")?,
        AbiVersion::declared("extract.decode.v1")?,
        BTreeSet::new(),
        BTreeSet::from([ContractId::declared("record.sec.number")?]),
    );
    assert!(result.is_err());
    Ok(())
}

#[test]
fn non_acquisition_component_cannot_request_network() -> anyhow::Result<()> {
    let result = ComponentDescriptor::validated(
        ComponentId::declared("sec.decoder")?,
        ComponentVersion::declared("1.0.0")?,
        ComponentContract::DecodeDocument,
        object("application/wasm")?,
        AbiVersion::declared("extract.decode.v1")?,
        BTreeSet::from([HostCapability::HttpApprovedSource]),
        BTreeSet::from([ContractId::declared("record.sec.number")?]),
    );
    assert!(result.is_err());
    Ok(())
}

#[test]
fn valid_component_descriptor_round_trips() -> anyhow::Result<()> {
    let descriptor = ComponentDescriptor::validated(
        ComponentId::declared("sec.decoder")?,
        ComponentVersion::declared("1.0.0")?,
        ComponentContract::DecodeDocument,
        object("application/wasm+component")?,
        AbiVersion::declared("extract.decode.v1")?,
        BTreeSet::from([
            HostCapability::ReadInputObject,
            HostCapability::WriteIntermediateObject,
        ]),
        BTreeSet::from([ContractId::declared("record.sec.number")?]),
    )?;
    let decoded: ComponentDescriptor = serde_json::from_slice(&serde_json::to_vec(&descriptor)?)?;
    assert_eq!(descriptor, decoded);
    Ok(())
}

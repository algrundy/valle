use std::collections::BTreeSet;
use virgil_core::{
    components::{AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId},
    objects::{ContentDigest, ObjectRef, SignedObjectRef},
};
use virgild::{
    proto::domain::ComponentRelease,
    service::aux::{validate_release, validate_subject_segment},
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

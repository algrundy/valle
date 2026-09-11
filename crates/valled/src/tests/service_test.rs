use std::collections::BTreeSet;
use valle_core::{
    components::{
        AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId,
        WIT_CONTRACT_MEDIA_TYPE,
    },
    objects::{ContentDigest, ObjectRef, SignedObjectRef},
    releases::{COMPONENT_DESCRIPTOR_SCHEMA_VERSION, ComponentRelease},
};
use valled::service::aux::validate_subject_segment;

fn object(key: &str, media_type: &str) -> ObjectRef {
    ObjectRef::immutable(
        "primary",
        "valle-components",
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
        component_id: "valle.csv-to-json".to_owned(),
        version: "0.1.0".to_owned(),
        descriptor_ref: SignedObjectRef {
            payload_kind: "component_descriptor".into(),
            schema_version: COMPONENT_DESCRIPTOR_SCHEMA_VERSION,
            object: object("descriptors/blake3/descriptor.json", "application/json"),
            signing_key_id: "development".into(),
            signature: vec![1],
        },
        descriptor: ComponentDescriptor {
            component_id: ComponentId::declared("valle.csv-to-json").unwrap(),
            version: ComponentVersion::declared("0.1.0").unwrap(),
            abi: AbiVersion::declared("valle:vact-demo@0.1.0").unwrap(),
            wit_contract: object("contracts/component.wit", WIT_CONTRACT_MEDIA_TYPE),
            artifact,
            accepts: BTreeSet::from([ContractId::declared("document.csv").unwrap()]),
            emits: BTreeSet::from([ContractId::declared("records.csv.json").unwrap()]),
            required_capabilities: BTreeSet::new(),
            default_limits: None,
            catalog: valle_core::components::ComponentCatalog::minimal(
                "catalog/csv-to-json",
                "CSV to JSON",
                "Converts CSV documents into JSON records.",
                valle_core::components::ComponentCatalogKind::Extractor,
                valle_core::components::ComponentExecutionMode::Job,
                "extractor",
                "documents",
                &BTreeSet::from([ContractId::declared("document.csv").unwrap()]),
                &BTreeSet::from([ContractId::declared("records.csv.json").unwrap()]),
            ),
        },
    }
}

#[test]
fn accepts_vact_component_identity() {
    assert!(release().validate().is_ok());
}

#[test]
fn rejects_subject_injection() {
    assert!(validate_subject_segment("system", "extract.*").is_err());
    assert!(validate_subject_segment("system", "extract.worker").is_err());
}

#[test]
fn rejects_release_identity_mismatch() {
    let mut release = release();
    release.version = "0.2.0".to_owned();
    assert!(release.validate().is_err());
}

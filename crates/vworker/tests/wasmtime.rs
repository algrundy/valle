use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

use valle_core::{
    artifacts::VerifiedArtifact,
    components::{
        AbiVersion, ComponentDescriptor, ComponentId, ComponentVersion, ContractId, HostCapability,
        WIT_CONTRACT_MEDIA_TYPE,
    },
    context::ExecutionContext,
    jobs::InvocationLimits,
    objects::{ContentDigest, ObjectRef},
    runtime::{ComponentInput, VactRuntime},
};
use vworker::adapters::WasmtimeVactEngine;

/// End-to-end ABI smoke test using the component built by the sibling Vact
/// workspace. It is ignored in ordinary CI because the Wasm build artifact is
/// intentionally not duplicated in this repository.
#[tokio::test]
#[ignore = "requires vact_csv_to_json.component.wasm from the sibling Vact workspace"]
async fn executes_the_real_csv_component_through_the_vact_host() -> anyhow::Result<()> {
    let vact = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../vact");
    let component_path =
        vact.join("target/wasm32-unknown-unknown/release/vact_csv_to_json.component.wasm");
    let input_path = vact.join("fixtures/companies.csv");
    let wit_path = vact.join("wit/component-v1.wit");
    anyhow::ensure!(
        component_path.is_file(),
        "build the Vact CSV component before running this ignored smoke test"
    );

    let component_bytes = tokio::fs::read(&component_path).await?;
    let input_bytes = tokio::fs::read(&input_path).await?;
    let wit_bytes = tokio::fs::read(&wit_path).await?;
    let component_artifact = verified(&component_path, &component_bytes)?;
    let input_artifact = verified(&input_path, &input_bytes)?;
    let wit_artifact = verified(&wit_path, &wit_bytes)?;
    let descriptor = ComponentDescriptor {
        component_id: ComponentId::declared("valle.csv-to-json")?,
        version: ComponentVersion::declared("0.1.0")?,
        abi: AbiVersion::declared(vact_host_bindings::ABI)?,
        wit_contract: object("component-v1.wit", WIT_CONTRACT_MEDIA_TYPE, &wit_bytes)?,
        artifact: object(
            "vact_csv_to_json.component.wasm",
            "application/wasm+component",
            &component_bytes,
        )?,
        accepts: BTreeSet::from([ContractId::declared("document.csv")?]),
        emits: BTreeSet::from([ContractId::declared("records.csv.json")?]),
        required_capabilities: BTreeSet::from([
            HostCapability::ReadInputObject,
            HostCapability::WriteOutputObject,
        ]),
        default_limits: None,
        catalog: valle_core::components::ComponentCatalog::minimal(
            "catalog/csv-to-json",
            "CSV to JSON",
            "Converts CSV documents into JSON records.",
            valle_core::components::ComponentCatalogKind::Extractor,
            valle_core::components::ComponentExecutionMode::Job,
            "extractor",
            "documents",
            &BTreeSet::from([ContractId::declared("document.csv")?]),
            &BTreeSet::from([ContractId::declared("records.csv.json")?]),
        ),
    };
    let limits = InvocationLimits {
        maximum_memory_bytes: 64 * 1024 * 1024,
        maximum_fuel: 10_000_000,
        timeout_ms: 5_000,
        maximum_output_bytes: 1024 * 1024,
    };
    let engine = WasmtimeVactEngine::new()?;
    let compiled = engine
        .compile(&descriptor, &component_artifact, &wit_artifact)
        .await?;
    let outputs = engine
        .execute(
            Arc::clone(&compiled),
            "job-test",
            "csv-to-json",
            &BTreeMap::from([("output-format".into(), "json".into())]),
            &[ComponentInput {
                contract: ContractId::declared("document.csv")?,
                artifact: input_artifact,
            }],
            &descriptor,
            &limits,
            &ExecutionContext::public("execution-test", "trace-test"),
        )
        .await
        .map_err(|failure| anyhow::anyhow!("{}: {}", failure.code, failure.message))?;

    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].contract.as_str(), "records.csv.json");
    assert_eq!(outputs[0].emitted_records, 2);
    let rows: serde_json::Value = serde_json::from_slice(&outputs[0].bytes)?;
    assert_eq!(rows.as_array().map(Vec::len), Some(2));
    assert_eq!(rows[0]["name"], "Apple, Inc.");

    // The second job checks the resident-instance path: the compiled module
    // and initialized guest resource are both reused with fresh host inputs.
    let outputs = engine
        .execute(
            Arc::clone(&compiled),
            "job-test-2",
            "csv-to-json",
            &BTreeMap::from([("output-format".into(), "json".into())]),
            &[ComponentInput {
                contract: ContractId::declared("document.csv")?,
                artifact: verified(&input_path, &input_bytes)?,
            }],
            &descriptor,
            &limits,
            &ExecutionContext::public("execution-test-2", "trace-test-2"),
        )
        .await
        .map_err(|failure| anyhow::anyhow!("{}: {}", failure.code, failure.message))?;
    assert_eq!(outputs.len(), 1);
    assert_eq!(outputs[0].emitted_records, 2);
    engine
        .shutdown()
        .await
        .map_err(|failure| anyhow::anyhow!("{}: {}", failure.code, failure.message))?;
    Ok(())
}

fn verified(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<VerifiedArtifact> {
    Ok(VerifiedArtifact::from_verified_path(
        path.to_owned(),
        ContentDigest::blake3(blake3::hash(bytes).to_hex().to_string())?,
        bytes.len() as u64,
    ))
}

fn object(key: &str, media_type: &str, bytes: &[u8]) -> anyhow::Result<ObjectRef> {
    ObjectRef::immutable(
        "local",
        "test",
        key,
        ContentDigest::blake3(blake3::hash(bytes).to_hex().to_string())?,
        bytes.len() as u64,
        media_type,
    )
}

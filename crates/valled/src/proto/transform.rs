//! Transform-catalog authority carried by a deployment.
//!
//! A deployment pins *where* a transform binding may look — its namespace —
//! and *what shape* a transform must have — its contracts. It deliberately
//! does not pin which revision runs: that is the catalog's active pointer,
//! resolved to an exact digest only when a job is scheduled.

use std::collections::BTreeMap;

use serde::Deserialize;
use valle_core::{
    components::ContractId,
    objects::ContentDigest,
    services::{FACT_PROVENANCE_CONTRACT, TransformNamespace, TransformRef, VerifiedTransformDefinition},
};

use crate::proto::{deploy::DeploymentPlan, security::NativeServiceRuntime};

/// The native service whose bindings resolve transforms from the catalog.
pub const TRANSFORM_SERVICE_ID: &str = "valle:vtransform";

/// What one transform binding in a deployment is authorized to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformBindingAuthority {
    pub world_id: String,
    pub runner_id: String,
    pub binding_id: String,
    pub namespace: TransformNamespace,
    pub input_contract: ContractId,
    pub output_contract: ContractId,
    pub requires_provenance: bool,
}

/// Only the fields Valled needs from one vtransform binding; the service
/// owns, and strictly validates, the rest of its configuration.
#[derive(Deserialize)]
struct BindingWire {
    transform_namespace: TransformNamespace,
    input_contract: ContractId,
    output_contract: ContractId,
    facts: Option<FactWire>,
}

#[derive(Deserialize)]
struct FactWire {
    provenance: Option<serde_json::Value>,
}

/// Every transform binding the deployment's resolved native services carry.
///
/// Fails, rather than skipping, when a transform service's configuration
/// cannot be read: a binding Valled cannot check is a binding it cannot
/// authorize.
pub fn deployment_transform_bindings(
    deployment: &DeploymentPlan,
) -> anyhow::Result<Vec<TransformBindingAuthority>> {
    let mut bindings = Vec::new();
    for runner in &deployment.runners {
        let Some(native) = runner
            .service
            .as_ref()
            .and_then(|service| service.native.as_ref())
        else {
            continue;
        };
        for (binding_id, binding) in native_transform_bindings(native)? {
            bindings.push(TransformBindingAuthority {
                world_id: deployment.world_id.clone(),
                runner_id: runner.plan.tram_id.clone(),
                binding_id,
                namespace: binding.0,
                input_contract: binding.1,
                output_contract: binding.2,
                requires_provenance: binding.3,
            });
        }
    }
    Ok(bindings)
}

/// The transform authority for one binding of a resolved native service, or
/// `None` when that service does not execute catalog transforms.
pub fn native_transform_binding(
    world_id: &str,
    runner_id: &str,
    native: &NativeServiceRuntime,
    binding_id: &str,
) -> anyhow::Result<Option<TransformBindingAuthority>> {
    if native.descriptor.service_id.as_str() != TRANSFORM_SERVICE_ID {
        return Ok(None);
    }
    let mut bindings = native_transform_bindings(native)?;
    let (namespace, input_contract, output_contract, requires_provenance) =
        bindings.remove(binding_id).ok_or_else(|| {
            anyhow::anyhow!("transform service configuration has no binding `{binding_id}`")
        })?;
    Ok(Some(TransformBindingAuthority {
        world_id: world_id.to_owned(),
        runner_id: runner_id.to_owned(),
        binding_id: binding_id.to_owned(),
        namespace,
        input_contract,
        output_contract,
        requires_provenance,
    }))
}

type BindingShape = (TransformNamespace, ContractId, ContractId, bool);

fn native_transform_bindings(
    native: &NativeServiceRuntime,
) -> anyhow::Result<BTreeMap<String, BindingShape>> {
    let descriptor = &native.descriptor;
    if descriptor.service_id.as_str() != TRANSFORM_SERVICE_ID {
        return Ok(BTreeMap::new());
    }
    let configured = native
        .configuration
        .get("bindings")
        .and_then(serde_json::Value::as_object)
        .filter(|bindings| !bindings.is_empty())
        .ok_or_else(|| anyhow::anyhow!("transform service configuration declares no bindings"))?;
    let mut bindings = BTreeMap::new();
    for (binding_id, value) in configured {
        let wire = BindingWire::deserialize(value).map_err(|error| {
            anyhow::anyhow!("transform binding `{binding_id}` is not authorizable: {error}")
        })?;
        wire.transform_namespace.validate()?;
        let requires_provenance = wire.facts.is_some_and(|facts| facts.provenance.is_some());
        anyhow::ensure!(
            !requires_provenance || descriptor.accepts.iter()
                .any(|contract| contract.as_str() == FACT_PROVENANCE_CONTRACT),
            "transform binding `{binding_id}` uses capture provenance its service does not declare"
        );
        anyhow::ensure!(
            descriptor.accepts.contains(&wire.input_contract)
                && descriptor.emits.contains(&wire.output_contract),
            "transform binding `{binding_id}` uses contracts its service does not declare"
        );
        bindings.insert(
            binding_id.clone(),
            (
                wire.transform_namespace,
                wire.input_contract,
                wire.output_contract,
                requires_provenance,
            ),
        );
    }
    Ok(bindings)
}

/// One stored transform revision, exactly as the catalog returned it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransformRevisionRecord {
    pub namespace: TransformNamespace,
    pub reference: TransformRef,
    pub input_contract: ContractId,
    pub output_contract: ContractId,
    pub definition: Vec<u8>,
}

impl TransformRevisionRecord {
    /// Re-derives everything the row claims from its bytes. A row whose
    /// digest, identity, or contracts disagree with its definition is refused.
    pub fn verify(&self) -> anyhow::Result<VerifiedTransformDefinition> {
        let verified =
            VerifiedTransformDefinition::verify(&self.definition, &self.reference.digest)?;
        anyhow::ensure!(
            verified.matches(&self.reference),
            "transform `{}` revision {} does not match its stored definition",
            self.reference.id,
            self.reference.revision
        );
        anyhow::ensure!(
            verified.definition.input_contract == self.input_contract
                && verified.definition.output_contract == self.output_contract,
            "transform `{}` revision {} contracts do not match its declared metadata",
            self.reference.id,
            self.reference.revision
        );
        Ok(verified)
    }

    pub fn is_compatible_with(&self, binding: &TransformBindingAuthority) -> bool {
        self.namespace == binding.namespace
            && self.input_contract == binding.input_contract
            && self.output_contract == binding.output_contract
            && self.verify().is_ok_and(|verified| {
                verified.definition.uses_fact_provenance() == binding.requires_provenance
            })
    }
}

/// Builds a record from catalog columns, validating each typed field.
pub fn revision_record(
    namespace: TransformNamespace,
    transform_id: String,
    revision: i32,
    digest: &str,
    input_contract: String,
    output_contract: String,
    definition: Vec<u8>,
) -> anyhow::Result<TransformRevisionRecord> {
    let reference = TransformRef {
        id: transform_id,
        revision: u32::try_from(revision)?,
        digest: ContentDigest::blake3(digest)?,
    };
    reference.validate()?;
    Ok(TransformRevisionRecord {
        namespace,
        reference,
        input_contract: ContractId::declared(input_contract)?,
        output_contract: ContractId::declared(output_contract)?,
        definition,
    })
}

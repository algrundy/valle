mod aux;
mod routes;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};
use uuid::Uuid;
use valang::{ConfigValue, SystemManifest, ValangManifest};
use valle_core::plans::{ReplicaPolicy, RuntimeLane, TramPlan};
use valle_core::services::NativeServiceDescriptor;

use crate::deploy::planner::aux::{deployed_runner, runner};
use crate::proto::deploy::{ContainerSpec, DeploymentConfig, DeploymentPlan};

/// Lowers every authored world into independently scalable pooled-system and
/// resident-service runners. `TramPlan` is retained as the compatibility wire
/// name for either runner plan; domain tram identities never appear in
/// deployment topology.
pub fn compile(
    manifest_digest: &str,
    manifest: &ValangManifest,
    config: &DeploymentConfig,
) -> anyhow::Result<Vec<DeploymentPlan>> {
    anyhow::ensure!(
        !manifest.worlds.is_empty(),
        "a deployment requires at least one world"
    );
    let mut deployments = Vec::with_capacity(manifest.worlds.len());

    for world in &manifest.worlds {
        let deployment_id = Uuid::now_v7();
        let mut runners = Vec::<(TramPlan, ReplicaPolicy)>::new();
        let mut bound = BTreeMap::<&str, &SystemManifest>::new();
        for declared in &world.systems {
            let system = manifest
                .systems
                .iter()
                .find(|system| system.id == declared.system)
                .ok_or_else(|| anyhow::anyhow!("missing system `{}`", declared.system))?;
            anyhow::ensure!(
                system.version == declared.version,
                "system `{}` version does not match its world binding",
                system.id
            );
            bound.insert(system.id.as_str(), system);
            let candidate = runner(world, system, deployment_id)?;
            system.runtime.validate(system.runtime_lane)?;
            let replicas = system.runtime.replicas.clone();
            if system.runtime_lane == RuntimeLane::System
                && let Some((existing, existing_replicas)) = runners
                    .iter_mut()
                    .find(|(runner, _)| runner.tram_id == system.run_on)
            {
                anyhow::ensure!(
                    existing.transport == candidate.transport
                        && existing.security == candidate.security
                        && existing.audit == candidate.audit
                        && existing.worker == candidate.worker
                        && *existing_replicas == replicas,
                    "systems grouped into runner `{}` have incompatible runtime policy",
                    system.run_on
                );
                existing.bindings.extend(candidate.bindings);
                existing.systems.extend(candidate.systems);
            } else {
                runners.push((candidate, replicas));
            }
        }
        anyhow::ensure!(
            !runners.is_empty(),
            "world `{}` contains no executable installations",
            world.id
        );

        // Routes resolve against grouped runners, so a route's target subject
        // names the runner that will actually be deployed. This must stay
        // ahead of `deployed_runner`, which serializes and hashes the plan.
        routes::attach(world, &bound, deployment_id, &mut runners)?;
        routes::attach_page_index(world, &bound, &mut runners)?;

        let runners = runners
            .into_iter()
            .map(|(plan, replicas)| deployed_runner(plan, &config.plan_bucket, replicas))
            .collect::<Result<_, _>>()?;
        deployments.push(DeploymentPlan {
            schema_version: 5,
            deployment_id,
            // Compatibility field: in v3 this carries the world id.
            world_id: world.id.clone(),
            manifest_digest: manifest_digest.into(),
            container: ContainerSpec::vworker(&config.worker_image),
            runners,
        });
    }
    Ok(deployments)
}

/// Resolves every resident runner to one immutable native-service descriptor
/// and generates the Sact configuration mounted into that runner's pod.
///
/// The descriptor source is deliberately injected. The demo can load a static
/// descriptor set; the signed VGate release resolver can replace that source
/// without teaching the Kubernetes renderer about catalogs or registries.
pub fn attach_native_services(
    manifest: &ValangManifest,
    deployments: &mut [DeploymentPlan],
    descriptors: &[NativeServiceDescriptor],
) -> anyhow::Result<()> {
    let mut identities = BTreeSet::new();
    for descriptor in descriptors {
        descriptor.validate()?;
        anyhow::ensure!(
            identities.insert((
                descriptor.service_id.as_str().to_owned(),
                descriptor.version.as_str().to_owned()
            )),
            "duplicate native service descriptor `{}@{}`",
            descriptor.service_id.as_str(),
            descriptor.version.as_str()
        );
    }

    for deployment in deployments {
        for runner in &mut deployment.runners {
            let Some(service) = runner.service.as_mut() else {
                continue;
            };
            let binding = runner
                .plan
                .bindings
                .first()
                .ok_or_else(|| anyhow::anyhow!("service runner has no binding"))?;
            let system = manifest
                .systems
                .iter()
                .find(|system| system.id == runner.plan.tram_id)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "service runner `{}` has no source system",
                        runner.plan.tram_id
                    )
                })?;
            let descriptor = resolve_native_service(system, descriptors)?.clone();
            let configuration =
                native_service_configuration(deployment.deployment_id, system, &descriptor)?;
            service.attach_native(descriptor, configuration, binding)?;
        }
    }
    Ok(())
}

fn resolve_native_service<'a>(
    system: &SystemManifest,
    descriptors: &'a [NativeServiceDescriptor],
) -> anyhow::Result<&'a NativeServiceDescriptor> {
    let matches = descriptors
        .iter()
        .filter(|descriptor| {
            descriptor.service_id.as_str() == system.uses.name
                && system
                    .uses
                    .version
                    .as_deref()
                    .is_none_or(|version| descriptor.version.as_str() == version)
        })
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [descriptor] => Ok(descriptor),
        [] => anyhow::bail!(
            "no native service descriptor resolves `{}`",
            system.uses.render()
        ),
        _ => anyhow::bail!(
            "native service `{}` resolves to multiple versions; pin a version",
            system.uses.name
        ),
    }
}

/// Renders the `service.json` mounted beside a resident service: Valled-owned
/// envelope fields plus the system's `with` map, values unchanged. VAPI calls
/// this with a placeholder deployment id to validate a draft against the
/// same document Valled will validate and mount.
pub fn native_service_configuration(
    deployment_id: Uuid,
    system: &SystemManifest,
    descriptor: &NativeServiceDescriptor,
) -> anyhow::Result<Value> {
    const RESERVED: [&str; 5] = [
        "schema_version",
        "deployment_id",
        "service_id",
        "runtime",
        "progress",
    ];
    for field in RESERVED {
        anyhow::ensure!(
            !system.with.contains_key(field),
            "service `{}` configuration cannot override Valled-owned field `{field}`",
            system.id
        );
    }

    let mut document = Map::new();
    document.insert("schema_version".into(), json!(1));
    document.insert("deployment_id".into(), json!(deployment_id));
    document.insert(
        "service_id".into(),
        json!(descriptor.runtime_service_id.as_deref().unwrap_or(&system.id)),
    );
    document.insert(
        "runtime".into(),
        json!({
            "listen_address": format!("127.0.0.1:{}", descriptor.http.port),
            "maximum_in_flight": system.runtime.concurrency,
            "shutdown_grace_seconds": 30,
            "request_timeout_seconds": 60
        }),
    );
    document.insert("progress".into(), json!({"maximum_detail": "lifecycle"}));
    for (name, value) in &system.with {
        document.insert(name.clone(), config_value(value));
    }
    Ok(Value::Object(document))
}

fn config_value(value: &ConfigValue) -> Value {
    match value {
        ConfigValue::Text(value) => Value::String(value.clone()),
        ConfigValue::Int(value) => json!(value),
        ConfigValue::Float(value) => json!(value.get()),
        ConfigValue::Bool(value) => json!(value),
        ConfigValue::List(values) => Value::Array(values.iter().map(config_value).collect()),
        ConfigValue::Object(values) => Value::Object(
            values
                .iter()
                .map(|(name, value)| (name.clone(), config_value(value)))
                .collect(),
        ),
    }
}

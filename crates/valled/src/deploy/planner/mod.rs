mod aux;

use uuid::Uuid;
use valang::ValangManifest;
use valle_core::plans::{ReplicaPolicy, RuntimeLane, TramPlan};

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

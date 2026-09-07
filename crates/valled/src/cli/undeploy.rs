use super::UndeployArgs;
use crate::{data::pgsql::pgpieces::runtime::UndeployReport, deploy::runtime::control_actuator};

pub async fn run(args: &UndeployArgs) -> anyhow::Result<()> {
    let repository = super::connect(&args.database_url).await?;
    let actuator = control_actuator().await?;

    let (world_id, deployment_id) = match (&args.world_id, &args.deployment_id) {
        (Some(wid), None) => {
            repository.request_undeploy_world(wid).await?;
            (Some(wid.clone()), None)
        }
        (None, Some(did)) => {
            let req = repository.request_undeploy_deployment(*did).await?;
            (req.world_id, Some(*did))
        }
        (Some(_), Some(_)) => {
            anyhow::bail!("cannot specify both --world-id and --deployment-id");
        }
        (None, None) => {
            anyhow::bail!("either --world-id or --deployment-id must be specified");
        }
    };

    // Run one reconciliation pass to execute the stopping cleanup
    let reconcile = repository
        .reconcile_runtime(actuator.as_ref(), world_id.as_deref(), deployment_id)
        .await?;

    let mut instances_removed = Vec::new();
    let mut consumers_removed = Vec::new();
    let mut final_status = "stopped".to_string();
    let mut error = None;

    if reconcile.deployments.is_empty() {
        final_status = "stopped".to_string();
    } else {
        for dep in &reconcile.deployments {
            if let Some(cleanup) = &dep.cleanup {
                instances_removed.extend(cleanup.instances_removed.clone());
                consumers_removed.extend(cleanup.consumers_removed.clone());
            }
            if dep.status != "stopped" {
                final_status = dep.status.clone();
                if let Some(err) = &dep.last_error {
                    error = Some(err.clone());
                }
            }
        }
    }

    let completed = final_status == "stopped";

    let report = UndeployReport {
        world_id,
        deployment_id,
        status: final_status,
        requested: true,
        completed,
        instances_removed,
        consumers_removed,
        error,
    };

    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

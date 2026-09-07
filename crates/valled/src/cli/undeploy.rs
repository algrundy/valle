use crate::deploy::runtime::control_actuator;
use super::UndeployArgs;

pub async fn run(args: &UndeployArgs) -> anyhow::Result<()> {
    let repository = super::connect(&args.database_url).await?;
    let actuator = control_actuator()?;

    let report = match (&args.world_id, &args.deployment_id) {
        (Some(world_id), _) => {
            actuator.stop_world(world_id).await?;
            repository.undeploy_world(world_id).await?
        }
        (None, Some(deployment_id)) => {
            actuator.stop(*deployment_id).await?;
            repository.undeploy_deployment(*deployment_id).await?
        }
        (None, None) => {
            anyhow::bail!("either --world-id or --deployment-id must be specified");
        }
    };

    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}


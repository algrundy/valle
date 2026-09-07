use crate::deploy::runtime::control_actuator;
use super::ReconcileArgs;

pub async fn run(args: &ReconcileArgs) -> anyhow::Result<()> {
    let repository = super::connect(&args.database_url).await?;
    let actuator = control_actuator()?;

    let report = repository
        .reconcile_runtime(
            actuator.as_ref(),
            args.world_id.as_deref(),
            args.deployment_id,
        )
        .await?;

    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}


use super::ReconcileArgs;
use crate::deploy::runtime::reconciliation_actuator;

pub async fn run(args: &ReconcileArgs) -> anyhow::Result<()> {
    let repository = super::connect(&args.database_url).await?;
    let actuator = reconciliation_actuator().await?;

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

use super::StatusArgs;

pub async fn run(args: &StatusArgs) -> anyhow::Result<()> {
    let repository = super::connect(&args.database_url).await?;
    let status = repository
        .submission_status(args.submission_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("submission {} does not exist", args.submission_id))?;
    println!("{}", serde_json::to_string_pretty(&status)?);
    Ok(())
}

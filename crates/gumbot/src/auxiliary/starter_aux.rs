use crate::db::genesis::GEN_PLUMBS;

pub async fn run_migrations() -> anyhow::Result<()> {
    let pool = crate::db::auxiliary::get_db_pool();
    sqlx::query(GEN_PLUMBS).execute(pool).await?;
    Ok(())
}

pub fn normalize_cron(schedule: &str) -> String {
    let parts: Vec<&str> = schedule.split_whitespace().collect();

    match parts.len() {
        5 => format!("0 {}", schedule),
        _ => schedule.to_string(),
    }
}

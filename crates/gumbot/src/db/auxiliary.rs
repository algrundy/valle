use once_cell::sync::OnceCell;
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};

static DB_POOL: OnceCell<SqlitePool> = OnceCell::new();

pub async fn init_db_pool(database_url: &str) -> anyhow::Result<()> {
    let pool = SqlitePoolOptions::new()
        .max_connections(5) // SQLite doesn't love high concurrency
        .connect(database_url)
        .await?;

    DB_POOL
        .set(pool)
        .map_err(|_| anyhow::anyhow!("DB pool already initialized"))?;

    Ok(())
}

pub fn get_db_pool() -> &'static SqlitePool {
    DB_POOL.get().expect("DB pool not initialized")
}

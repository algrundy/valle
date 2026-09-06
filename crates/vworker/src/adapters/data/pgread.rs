
use sqlx::{PgPool, postgres::PgPoolOptions};


pub struct PostgresReadClient {
    pub pool: PgPool,
}

impl PostgresReadClient {
    pub async fn connect(url: &str, maximum_connections: u32) -> anyhow::Result<Self> {
        anyhow::ensure!(
            maximum_connections > 0,
            "Postgres pool size must be positive"
        );
        let pool = PgPoolOptions::new()
            .max_connections(maximum_connections)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .after_connect(|connection, _| {
                Box::pin(async move {
                    sqlx::query("SET default_transaction_read_only = on")
                        .execute(connection)
                        .await?;
                    Ok(())
                })
            })
            .connect(url)
            .await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}
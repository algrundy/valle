use std::{sync::Arc, time::Duration};

use sqlx::postgres::PgPoolOptions;
use virgild::{JetStreamPublisher, OutboxRelay, PostgresRepository};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let database_url = std::env::var("DATABASE_URL")?;
    let nats_url = std::env::var("NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".into());
    let pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&database_url)
        .await?;
    sqlx::migrate!().run(&pool).await?;
    let repository = Arc::new(PostgresRepository::new(pool));
    let client = async_nats::connect(nats_url).await?;
    let publisher = Arc::new(JetStreamPublisher::new(client));
    let relay = OutboxRelay::new(repository, publisher, 100)?;
    relay.run(Duration::from_millis(250)).await?;
    Ok(())
}

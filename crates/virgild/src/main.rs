use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    routing::{get, post},
};
use object_store::aws::AmazonS3Builder;
use sqlx::postgres::PgPoolOptions;
use virgild::{
    JetStreamPublisher, OutboxRelay, PostgresRepository,
    systems::{self, SystemService},
};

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
    let repository = Arc::new(PostgresRepository::new(pool.clone()));
    let client = async_nats::connect(nats_url).await?;
    let publisher = Arc::new(JetStreamPublisher::new(client));
    let relay = OutboxRelay::new(repository, publisher, 100)?;
    tokio::spawn(async move {
        if let Err(error) = relay.run(Duration::from_millis(250)).await {
            tracing::error!(%error, "outbox relay stopped");
        }
    });

    let bucket = std::env::var("VIRGIL_SYSTEM_BUCKET").unwrap_or_else(|_| "virgil-systems".into());
    let objects = AmazonS3Builder::new()
        .with_endpoint(std::env::var("MINIO_ENDPOINT")?)
        .with_bucket_name(&bucket)
        .with_region(std::env::var("MINIO_REGION").unwrap_or_else(|_| "us-east-1".into()))
        .with_access_key_id(std::env::var("MINIO_ACCESS_KEY")?)
        .with_secret_access_key(std::env::var("MINIO_SECRET_KEY")?)
        .with_allow_http(boolean("MINIO_ALLOW_HTTP", false)?)
        .with_virtual_hosted_style_request(false)
        .build()?;
    let service = SystemService::new(pool, Arc::new(objects), bucket);
    let app = Router::new()
        .route("/v1/development/subsystems", post(systems::publish))
        .route("/v1/development/deployments", post(systems::deploy))
        .route(
            "/v1/development/topology/{digest}",
            get(systems::get_topology),
        )
        .with_state(service);
    let address = std::env::var("VIRGILD_LISTEN").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(&address).await?;
    tracing::info!(%address, "virgild development API listening");
    axum::serve(listener, app).await?;
    Ok(())
}

fn boolean(name: &str, default: bool) -> anyhow::Result<bool> {
    match std::env::var(name) {
        Ok(value) => value
            .parse()
            .map_err(|_| anyhow::anyhow!("{name} must be true or false")),
        Err(std::env::VarError::NotPresent) => Ok(default),
        Err(error) => Err(error.into()),
    }
}

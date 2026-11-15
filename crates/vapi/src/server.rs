use std::{net::SocketAddr, str::FromStr};

use anyhow::Context;
use http::{
    HeaderValue, Method,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderName},
};
use tonic::transport::Server;
use tower_http::cors::CorsLayer;

use crate::{
    AppState,
    proto::{
        FILE_DESCRIPTOR_SET, build_service_server::BuildServiceServer,
        composer_service_server::ComposerServiceServer,
        document_service_server::DocumentServiceServer,
        execution_service_server::ExecutionServiceServer,
        mission_service_server::MissionServiceServer, query_service_server::QueryServiceServer,
        tram_service_server::TramServiceServer, upload_service_server::UploadServiceServer,
    },
    services::{
        BuildApi, ComposerApi, DocumentApi, ExecutionApi, MinioBuckets, MissionApi, QueryApi,
        TramApi, UploadApi,
    },
};

#[derive(Clone, Debug)]
pub struct ServerConfig {
    pub address: SocketAddr,
}

impl ServerConfig {
    pub fn from_env() -> anyhow::Result<Self> {
        let raw = std::env::var("VAPI_ADDRESS").unwrap_or_else(|_| "127.0.0.1:50051".into());
        Ok(Self {
            address: SocketAddr::from_str(&raw)
                .with_context(|| format!("invalid VAPI_ADDRESS: {raw}"))?,
        })
    }
}

pub async fn serve(config: ServerConfig, state: AppState) -> anyhow::Result<()> {
    let facts = crate::services::FactApi::from_env()?;
    anyhow::ensure!(
        !facts.enabled() || config.address.ip().is_loopback(),
        "fact queries currently require a loopback VAPI_ADDRESS"
    );
    if std::env::var("VAPI_FACTS_ONLY").is_ok_and(|value| value == "true") {
        return crate::services::serve_facts(config, facts).await;
    }
    let upload = UploadApi::from_env()?;
    anyhow::ensure!(
        !upload.enabled() || config.address.ip().is_loopback(),
        "PDF ingress currently requires a loopback VAPI_ADDRESS"
    );
    let vgate = std::sync::Arc::new(crate::vgate::VgateClient::from_env()?);
    let packs = std::sync::Arc::new(crate::packs::PackRegistry::from_env()?);
    let mut composer = ComposerApi::new(state.clone())
        .with_vgate(vgate)
        .with_packs(packs);
    if let Some(schemas) = schema_source_from_env() {
        composer = composer.with_schema_source(schemas);
    } else {
        tracing::warn!(
            "MINIO_ENDPOINT is unset; native-service settings cannot be checked against their pinned schemas, so compositions using them are not deployable"
        );
    }
    let mut execution = ExecutionApi::default().with_page_index_path(
        std::env::var_os("VAPI_PAGE_INDEX_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| ".local-k3s/page-search/index".into()),
    ).with_fec_reader_from_env()?;
    let mut mission_pool = None;
    let local_scheduling =
        std::env::var("VAPI_LOCAL_SCHEDULING").is_ok_and(|value| value == "true");
    anyhow::ensure!(
        !local_scheduling || config.address.ip().is_loopback(),
        "development scheduling requires a loopback VAPI_ADDRESS"
    );
    if let Ok(url) = std::env::var("VAPI_DATABASE_URL") {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(5)
            .acquire_timeout(std::time::Duration::from_secs(5))
            .connect_lazy(&url)
            .context("invalid VAPI_DATABASE_URL")?;
        // Drafts live in Valled's schema; apply the same embedded migrations
        // Valled applies, so Vapi never runs against a schema it predates.
        valled::data::pgsql::MIGRATOR
            .run(&pool)
            .await
            .context("could not apply Valled's migrations through VAPI_DATABASE_URL")?;
        composer = composer
            .with_local_retirement(local_scheduling)
            .with_store(std::sync::Arc::new(
                crate::services::PgCompositionStore::new(pool.clone()),
            ))
            .with_inbox(std::sync::Arc::new(
                valled::data::pgsql::postgres::PostgresRepository::new(pool.clone()),
            ));
        mission_pool = Some(pool.clone());
        if local_scheduling {
            execution = execution.with_pool(pool);
        }
    } else {
        tracing::warn!(
            "VAPI_DATABASE_URL is unset; composer deployments are disabled and drafts are kept in memory only (lost on restart)"
        );
    }
    let mut missions = MissionApi::new(composer.clone());
    if let Some(pool) = mission_pool {
        missions = missions.with_pool(pool);
    }
    let mut blueprints = crate::services::BlueprintApi::default();
    if let Some(objects) = MinioBuckets::from_env() {
        let objects = std::sync::Arc::new(objects);
        blueprints = blueprints.with_objects(objects.clone());
        execution = execution.with_objects(objects.clone());
        missions = missions.with_objects(objects);
    }
    // Vapi is the single page-index writer: the consumer shares this
    // process's index, so no second Tantivy writer ever opens the directory.
    if execution.indexes_completions()
        && !std::env::var("VAPI_PAGE_INDEX_CONSUMER").is_ok_and(|value| value == "false")
    {
        let nats_url =
            std::env::var("NATS_URL").unwrap_or_else(|_| "nats://127.0.0.1:4222".into());
        tokio::spawn(crate::services::page_index::supervise(
            execution.clone(),
            nats_url,
        ));
    }
    let (health_reporter, health_service) = tonic_health::server::health_reporter();
    health_reporter
        .set_serving::<QueryServiceServer<QueryApi>>()
        .await;

    let reflection = tonic_reflection::server::Builder::configure()
        .register_encoded_file_descriptor_set(FILE_DESCRIPTOR_SET)
        .build_v1()?;

    let cors = CorsLayer::new()
        .allow_origin([
            HeaderValue::from_static("http://localhost:5173"),
            HeaderValue::from_static("http://127.0.0.1:5173"),
            HeaderValue::from_static("vux://app"),
        ])
        .allow_methods([Method::POST])
        .allow_headers([
            CONTENT_TYPE,
            AUTHORIZATION,
            HeaderName::from_static("x-grpc-web"),
            HeaderName::from_static("x-user-agent"),
            HeaderName::from_static("grpc-timeout"),
        ])
        .expose_headers([
            HeaderName::from_static("grpc-status"),
            HeaderName::from_static("grpc-message"),
            HeaderName::from_static("grpc-status-details-bin"),
        ]);

    tracing::info!(address = %config.address, "vapi listening");
    Server::builder()
        .accept_http1(true)
        .layer(cors)
        .layer(tonic_web::GrpcWebLayer::new())
        .add_service(health_service)
        .add_service(crate::proto::fact_service_server::FactServiceServer::new(
            facts,
        ))
        .add_service(reflection)
        .add_service(QueryServiceServer::new(QueryApi(state.clone())))
        .add_service(TramServiceServer::new(TramApi(state.clone())))
        .add_service(DocumentServiceServer::new(DocumentApi(state.clone())))
        .add_service(UploadServiceServer::new(upload).max_decoding_message_size(36 * 1024 * 1024))
        .add_service(ExecutionServiceServer::new(execution))
        .add_service(crate::proto::blueprint_service_server::BlueprintServiceServer::new(blueprints))
        .add_service(BuildServiceServer::new(BuildApi(state.clone())))
        .add_service(ComposerServiceServer::new(composer))
        .add_service(MissionServiceServer::new(missions))
        .serve_with_shutdown(config.address, shutdown_signal())
        .await?;
    Ok(())
}

/// Reads pinned configuration schemas from the same MinIO Valled reads them
/// from, with the `MINIO_*` settings VAPI's upload path already uses.
fn schema_source_from_env() -> Option<std::sync::Arc<dyn valled::deploy::schemas::SchemaSource>> {
    let endpoint = std::env::var("MINIO_ENDPOINT").ok()?;
    let config = valled::proto::deploy::DeploymentConfig {
        worker_image: String::new(),
        plan_bucket: String::new(),
        minio_endpoint: endpoint,
        minio_region: std::env::var("MINIO_REGION").unwrap_or_else(|_| "us-east-1".into()),
        minio_access_key: std::env::var("MINIO_ACCESS_KEY").ok()?,
        minio_secret_key: std::env::var("MINIO_SECRET_KEY").ok()?,
        minio_allow_http: std::env::var("MINIO_ALLOW_HTTP").is_ok_and(|value| value == "true"),
    };
    Some(std::sync::Arc::new(
        valled::deploy::schemas::ObjectStoreSchemas::new(config),
    ))
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown requested");
}

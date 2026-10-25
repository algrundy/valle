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
        execution_service_server::ExecutionServiceServer, query_service_server::QueryServiceServer,
        tram_service_server::TramServiceServer, upload_service_server::UploadServiceServer,
    },
    services::{BuildApi, ComposerApi, DocumentApi, ExecutionApi, QueryApi, TramApi, UploadApi},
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
    let upload = UploadApi::from_env()?;
    anyhow::ensure!(
        !upload.enabled() || config.address.ip().is_loopback(),
        "PDF ingress currently requires a loopback VAPI_ADDRESS"
    );
    let vgate = std::sync::Arc::new(crate::vgate::VgateClient::from_env()?);
    let mut composer = ComposerApi::new(state.clone()).with_vgate(vgate);
    let mut execution = ExecutionApi::default();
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
            .with_store(std::sync::Arc::new(
                crate::services::PgCompositionStore::new(pool.clone()),
            ))
            .with_inbox(std::sync::Arc::new(
                valled::data::pgsql::postgres::PostgresRepository::new(pool.clone()),
            ));
        if local_scheduling {
            execution = execution.with_pool(pool);
        }
    } else {
        tracing::warn!(
            "VAPI_DATABASE_URL is unset; composer deployments are disabled and drafts are kept in memory only (lost on restart)"
        );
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
        .add_service(reflection)
        .add_service(QueryServiceServer::new(QueryApi(state.clone())))
        .add_service(TramServiceServer::new(TramApi(state.clone())))
        .add_service(DocumentServiceServer::new(DocumentApi(state.clone())))
        .add_service(UploadServiceServer::new(upload).max_decoding_message_size(20 * 1024 * 1024))
        .add_service(ExecutionServiceServer::new(execution))
        .add_service(BuildServiceServer::new(BuildApi(state.clone())))
        .add_service(ComposerServiceServer::new(composer))
        .serve_with_shutdown(config.address, shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown requested");
}

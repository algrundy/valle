use std::net::SocketAddr;

use anyhow::Result;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use clap::Parser;
use gumbot::gumster::{GumsterConfig, JobRequest, Scheduler};
use serde_json::json;
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing::info;

use gumbot::gumster::CaptureRequest;
use gumbot::gumster::worker::CaptureCoreClient;

#[derive(Debug, Parser)]
struct Args {
    #[arg(long, default_value = "0.0.0.0:7790")]
    bind_addr: String,

    #[arg(long, default_value = "http://flow-worker:7780/flow")]
    flow_worker_url: String,

    #[arg(long, default_value = "http://capture-core:7780/capture")]
    capture_core_url: String,

    #[arg(long, default_value = "nats://nats:4222")]
    nats_url: String,

    #[arg(long, default_value_t = 2)]
    global_concurrency: usize,

    #[arg(long, default_value_t = 1)]
    per_host_concurrency: usize,

    #[arg(long, default_value_t = 2500)]
    per_host_delay_ms: u64,
}

#[derive(Clone)]
struct AppState {
    scheduler: gumbot::gumster::SchedulerHandle,
    capture: CaptureCoreClient,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let args = Args::parse();
    let cfg = GumsterConfig {
        bind_addr: args.bind_addr,
        flow_worker_url: args.flow_worker_url,
        nats_url: if args.nats_url.is_empty() {
            None
        } else {
            Some(args.nats_url)
        },
        global_concurrency: args.global_concurrency,
        per_host_concurrency: args.per_host_concurrency,
        per_host_delay_ms: args.per_host_delay_ms,
        ..Default::default()
    };

    let bind_addr: SocketAddr = cfg.bind_addr.parse()?;

    let capture_client = CaptureCoreClient::new(cfg.capture_core_url.clone());

    let (scheduler, handle) = Scheduler::new(cfg).await?;
    tokio::spawn(scheduler.run());

    let state = AppState {
        scheduler: handle,
        capture: capture_client,
    };

    let app = Router::new()
        .route("/health", get(health))
        .route("/jobs", post(enqueue_job))
        .route("/jobs/{job_id}", get(get_job))
        .route("/capture", post(capture))
        .layer(TraceLayer::new_for_http())
        .layer(CorsLayer::permissive())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(bind_addr).await?;
    info!(%bind_addr, "gumd started");
    axum::serve(listener, app).await?;
    Ok(())
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true, "service": "gumd" }))
}

async fn enqueue_job(
    State(state): State<AppState>,
    Json(req): Json<JobRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let flow_job = req.into_flow_job();
    let response = state
        .scheduler
        .enqueue(flow_job)
        .await
        .map_err(|err| (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    Ok(Json(json!(response)))
}

async fn get_job(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    match state.scheduler.get(&job_id).await {
        Some(record) => Ok(Json(json!(record))),
        None => Err((StatusCode::NOT_FOUND, format!("job not found: {job_id}"))),
    }
}

async fn capture(
    State(state): State<AppState>,
    Json(req): Json<CaptureRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let response = state
        .capture
        .capture(&req)
        .await
        .map_err(|err| (StatusCode::BAD_GATEWAY, err.to_string()))?;

    Ok(Json(response))
}

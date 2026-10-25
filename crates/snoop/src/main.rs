//! Local, replayable request timelines. JetStream is the event log for this
//! first slice; operational decisions never depend on Snoop's observations.
use std::{collections::HashSet, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{Context, Result, ensure};
use async_nats::jetstream::{self, stream};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use uuid::Uuid;

const STREAM: &str = "VALLE_SNOOP_PROGRESS_V1";
const SUBJECT_PREFIX: &str = "valle.snoop.progress";
const MAX_EVENTS_PER_TIMELINE: usize = 10_000;

type ApiError = (StatusCode, String);

#[derive(Parser)]
#[command(about = "Record and replay a Valle request timeline")]
struct Cli {
    #[arg(long, env = "SNOOP_NATS_URL", default_value = "nats://127.0.0.1:4222")]
    nats_url: String,
    #[arg(long, env = "SNOOP_NATS_TOKEN_FILE")]
    nats_token_file: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start the local event API; creates the durable stream if needed.
    Serve {
        #[arg(long, default_value = "127.0.0.1:8088")]
        listen: SocketAddr,
    },
    /// Replay events for the x-request-id returned by Vtrace.
    Timeline { request_id: Uuid },
}

#[derive(Clone)]
struct AppState {
    jetstream: jetstream::Context,
}

/// Compatible with Sact's ProgressEvent v1. Only identifiers, stages, safe
/// error codes and counters are accepted; source data and credentials are not.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProgressEvent {
    schema_version: u32,
    event_id: Uuid,
    operation_id: Uuid,
    request_id: Uuid,
    deployment_id: Uuid,
    service_id: String,
    stage: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    completed_units: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    total_units: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unit: Option<String>,
    occurred_at: DateTime<Utc>,
}

impl ProgressEvent {
    fn validate(&self) -> Result<()> {
        ensure!(self.schema_version == 1, "unsupported progress schema");
        ensure!(
            !self.service_id.is_empty()
                && self.service_id.len() <= 128
                && self
                    .service_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "invalid service id"
        );
        ensure!(
            matches!(
                self.stage.as_str(),
                "accepted"
                    | "preparing"
                    | "uploading"
                    | "reading"
                    | "verifying"
                    | "writing"
                    | "materializing"
                    | "committing"
                    | "retrying"
                    | "complete"
                    | "aborted"
                    | "failed"
            ),
            "invalid stage"
        );
        if let Some(code) = &self.code {
            ensure!(
                !code.is_empty()
                    && code.len() <= 64
                    && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "invalid failure code"
            );
            ensure!(self.stage == "failed", "failure code requires failed stage");
        }
        if let Some(total) = self.total_units {
            ensure!(
                self.completed_units.unwrap_or(0) <= total,
                "counter exceeds total"
            );
        }
        ensure!(
            self.completed_units.is_some() == self.unit.is_some(),
            "counter and unit must appear together"
        );
        if let Some(unit) = &self.unit {
            ensure!(
                matches!(unit.as_str(), "bytes" | "rows" | "parts" | "operations"),
                "invalid unit"
            );
        }
        Ok(())
    }

    fn terminal(&self) -> bool {
        matches!(self.stage.as_str(), "complete" | "failed" | "aborted")
    }
}

#[derive(Serialize)]
struct TimelineEntry {
    sequence: u64,
    event: ProgressEvent,
}

#[derive(Serialize)]
struct Timeline {
    request_id: Uuid,
    state: &'static str,
    events: Vec<TimelineEntry>,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let cli = Cli::parse();
    let client = match cli.nats_token_file {
        Some(path) => {
            let token = tokio::fs::read_to_string(path)
                .await
                .context("read NATS token file")?;
            async_nats::ConnectOptions::new()
                .token(token.trim().to_owned())
                .connect(&cli.nats_url)
                .await
        }
        None => {
            async_nats::ConnectOptions::new()
                .connect(&cli.nats_url)
                .await
        }
    }
    .context("connect to NATS")?;
    let state = AppState {
        jetstream: jetstream::new(client),
    };
    match cli.command {
        Command::Serve { listen } => serve(state, listen).await,
        Command::Timeline { request_id } => {
            let timeline = load_timeline(&state, request_id).await?;
            println!("{}", serde_json::to_string_pretty(&timeline)?);
            Ok(())
        }
    }
}

async fn serve(state: AppState, listen: SocketAddr) -> Result<()> {
    state
        .jetstream
        .get_or_create_stream(stream::Config {
            name: STREAM.into(),
            subjects: vec![format!("{SUBJECT_PREFIX}.*")],
            max_age: Duration::from_secs(7 * 24 * 60 * 60),
            max_messages: 2_000_000,
            storage: stream::StorageType::File,
            ..Default::default()
        })
        .await
        .context("create Snoop event stream")?;
    let router = Router::new()
        .route("/health/ready", get(ready))
        .route("/v1/events", post(record))
        .route("/v1/timelines/{request_id}", get(timeline))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(state);
    let listener = TcpListener::bind(listen).await.context("bind Snoop")?;
    tracing::info!(%listen, "snoop listening");
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    let _ = tokio::signal::ctrl_c().await;
}

async fn ready(State(state): State<AppState>) -> StatusCode {
    match state.jetstream.get_stream(STREAM).await {
        Ok(_) => StatusCode::NO_CONTENT,
        Err(error) => {
            tracing::warn!(%error, "snoop event stream unavailable");
            StatusCode::SERVICE_UNAVAILABLE
        }
    }
}

async fn record(
    State(state): State<AppState>,
    Json(event): Json<ProgressEvent>,
) -> Result<StatusCode, ApiError> {
    event
        .validate()
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    let subject = format!("{SUBJECT_PREFIX}.{}", event.request_id);
    let payload = serde_json::to_vec(&event)
        .map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "encode event".into()))?;
    let mut headers = async_nats::HeaderMap::new();
    headers.insert("Nats-Msg-Id", event.event_id.to_string().as_str());
    let persisted = async {
        state
            .jetstream
            .publish_with_headers(subject, headers, payload.into())
            .await?
            .await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    persisted.map_err(|error| {
        tracing::error!(%error, "could not persist Snoop event");
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "event store unavailable".into(),
        )
    })?;
    Ok(StatusCode::ACCEPTED)
}

async fn timeline(
    State(state): State<AppState>,
    Path(request_id): Path<Uuid>,
) -> Result<Json<Timeline>, ApiError> {
    let result = load_timeline(&state, request_id).await.map_err(|error| {
        tracing::error!(%error, %request_id, "timeline lookup failed");
        (
            StatusCode::SERVICE_UNAVAILABLE,
            "timeline unavailable".into(),
        )
    })?;
    if result.events.is_empty() {
        return Err((StatusCode::NOT_FOUND, "no events for request".into()));
    }
    Ok(Json(result))
}

async fn load_timeline(state: &AppState, request_id: Uuid) -> Result<Timeline> {
    let stream = state.jetstream.get_stream(STREAM).await?;
    let subject = format!("{SUBJECT_PREFIX}.{request_id}");
    let mut events = Vec::new();
    let mut seen = HashSet::new();
    let mut scanned = 0usize;
    let mut next_sequence = 1;
    loop {
        let message = match stream
            .get_first_raw_message_by_subject(&subject, next_sequence)
            .await
        {
            Ok(message) => message,
            Err(error) if error.kind() == stream::RawMessageErrorKind::NoMessageFound => break,
            Err(error) => return Err(error.into()),
        };
        let event: ProgressEvent =
            serde_json::from_slice(&message.payload).context("invalid stored Snoop event")?;
        event.validate()?;
        ensure!(
            event.request_id == request_id,
            "stored event request id mismatch"
        );
        next_sequence = message.sequence + 1;
        scanned += 1;
        ensure!(
            scanned <= MAX_EVENTS_PER_TIMELINE * 2,
            "timeline scan limit exceeded"
        );
        if seen.insert(event.event_id) {
            events.push(TimelineEntry {
                sequence: message.sequence,
                event,
            });
        }
        ensure!(
            events.len() <= MAX_EVENTS_PER_TIMELINE,
            "timeline exceeds event limit"
        );
    }
    let state = match events.last() {
        Some(entry) if entry.event.terminal() => match entry.event.stage.as_str() {
            "complete" => "complete",
            "failed" => "failed",
            _ => "aborted",
        },
        Some(_) => "incomplete",
        None => "missing",
    };
    Ok(Timeline {
        request_id,
        state,
        events,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_code_is_bounded_and_only_on_terminal_failure() {
        let mut event = ProgressEvent {
            schema_version: 1,
            event_id: Uuid::nil(),
            operation_id: Uuid::nil(),
            request_id: Uuid::nil(),
            deployment_id: Uuid::nil(),
            service_id: "vtrace".into(),
            stage: "failed".into(),
            code: Some("rpc_unavailable".into()),
            completed_units: None,
            total_units: None,
            unit: None,
            occurred_at: Utc::now(),
        };
        event.validate().unwrap();
        event.code = Some("secret:provider/url".into());
        assert!(event.validate().is_err());
        event.code = Some("rpc_unavailable".into());
        event.stage = "reading".into();
        assert!(event.validate().is_err());
    }
}

//! vproxy: policy-bound HTTPS egress for admitted page fetches.
//!
//! One Pingora server runs three services:
//! - the egress proxy ([`egress`]), listening only on a private Unix socket;
//! - the capture worker ([`worker`]), a background service that consumes
//!   vdupe's admitted `PageWork`, drives hops through the egress proxy, stages
//!   bodies ([`staging`]) and publishes capture references for vnet;
//! - an optional loopback readiness/metrics endpoint.
//!
//! - optionally, the runner listener ([`runner_egress`]): authenticated CONNECT
//!   tunnels to one target for Sact runners, plus `POST /v1/captures`, which
//!   stages the response a runner selected through the same manifest flow.
pub mod config;
pub mod egress;
pub mod fetch;
pub mod instructions;
pub mod limits;
pub mod policy;
pub mod resolve;
pub mod runner_egress;
pub mod staging;
pub mod worker;

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use object_store::ObjectStore;
use pingora::{
    apps::http_app::ServeHttp,
    protocols::http::ServerSession,
    server::{Server, configuration::ServerConf},
    services::{background::background_service, listening::Service},
};
use std::{os::unix::fs::PermissionsExt, sync::Arc, sync::atomic::Ordering};

/// Libraries whose debug output includes raw header values (Pingora prints
/// whole upstream response headers at DEBUG, which can echo credentials or
/// session cookies). Their events above INFO are always dropped, whatever
/// `RUST_LOG` says, including module-specific directives.
const HEADER_LOGGING_TARGETS: &[&str] = &["pingora", "hyper", "h2", "async_nats"];

/// Per-event predicate enforcing [`HEADER_LOGGING_TARGETS`].
pub fn header_safe(metadata: &tracing::Metadata<'_>) -> bool {
    *metadata.level() <= tracing::Level::INFO
        || !HEADER_LOGGING_TARGETS
            .iter()
            .any(|prefix| metadata.target().starts_with(prefix))
}

/// Installs the process logger: `RUST_LOG` (or `default`) plus [`header_safe`].
pub fn init_logging<W>(default: &str, writer: W) -> Result<()>
where
    W: for<'w> tracing_subscriber::fmt::MakeWriter<'w> + Send + Sync + 'static,
{
    use tracing_subscriber::{
        Layer, filter::filter_fn, layer::SubscriberExt, util::SubscriberInitExt,
    };
    let env =
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| default.into());
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(writer)
                .with_ansi(false)
                .with_filter(env)
                .with_filter(filter_fn(header_safe)),
        )
        .try_init()?;
    Ok(())
}

/// Injectable dependencies (tests substitute failing stores and resolvers).
pub struct Dependencies {
    pub staging_store: Arc<dyn ObjectStore>,
    pub resolver: Arc<dyn resolve::Resolver>,
}

impl Dependencies {
    pub fn production(loaded: &config::Loaded) -> Result<Self> {
        Ok(Self {
            staging_store: staging::open_store(&loaded.config.staging.url)?,
            resolver: Arc::new(resolve::SystemResolver),
        })
    }
}

/// Handles for observing a running server (tests, readiness).
#[derive(Clone)]
pub struct Handles {
    pub shared: Arc<fetch::Shared>,
    pub health: Arc<worker::Health>,
    /// Present when `listen.runner_egress` is configured.
    pub runner_egress: Option<Arc<runner_egress::TunnelCounters>>,
}

fn prepare_socket(path: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::FileTypeExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.file_type().is_socket(),
                "uds_path exists and is not a socket"
            );
            std::fs::remove_file(path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

pub fn build_server(loaded: config::Loaded, deps: Dependencies) -> Result<(Server, Handles)> {
    let limits = &loaded.config.limits;
    let conf = ServerConf {
        threads: limits.pingora_threads,
        grace_period_seconds: Some(limits.drain_seconds),
        graceful_shutdown_timeout_seconds: Some(5),
        upstream_keepalive_pool_size: limits.upstream_keepalive_pool_size,
        ..Default::default()
    };
    let mut server = Server::new_with_opt_and_conf(None, conf);
    server.bootstrap();

    let uds_path = loaded.config.listen.uds_path.clone();
    prepare_socket(&uds_path)?;
    let tickets = Arc::new(egress::Tickets::default());
    let mut proxy = pingora::proxy::http_proxy_service_with_name(
        &server.configuration,
        egress::EgressProxy {
            tickets: tickets.clone(),
        },
        "vproxy egress",
    );
    proxy.add_uds(
        uds_path.to_str().context("uds_path must be UTF-8")?,
        Some(std::fs::Permissions::from_mode(0o600)),
    );

    let readiness_addr = loaded.config.listen.readiness_addr.clone();
    let part_size = limits.buffer_bytes_per_capture;
    let shared = Arc::new(fetch::Shared {
        limits: limits::Limits::new(&loaded),
        staging: staging::Staging::new(
            deps.staging_store,
            &loaded.config.staging.prefix,
            part_size,
        ),
        loaded,
        tickets,
        resolver: deps.resolver,
        uds_path,
    });
    let runner_egress = match shared.loaded.config.listen.runner_egress.clone() {
        Some(settings) => Some(runner_egress_service(shared.clone(), &settings)?),
        None => None,
    };
    let health = Arc::new(worker::Health::default());
    let worker = background_service(
        "vproxy capture worker",
        worker::CaptureWorker::new(shared.clone(), health.clone()),
    );
    server.add_service(proxy);
    server.add_service(worker);
    let runner_egress = runner_egress.map(|(service, counters)| {
        server.add_service(service);
        counters
    });
    let handles = Handles {
        shared,
        health,
        runner_egress,
    };
    if let Some(addr) = readiness_addr {
        let mut service = Service::new("vproxy readiness".into(), Readiness(handles.clone()));
        service.add_tcp(&addr);
        server.add_service(service);
    }
    Ok((server, handles))
}

/// The runner-facing listener as a Pingora service (TLS unless the config is in
/// local test mode). Exposed so tests can run it without the capture worker.
pub fn runner_egress_service(
    shared: Arc<fetch::Shared>,
    settings: &config::RunnerEgressConfig,
) -> Result<(Service<runner_egress::RunnerEgress>, Arc<runner_egress::TunnelCounters>)> {
    let app = runner_egress::RunnerEgress::new(shared)?;
    let counters = app.counters.clone();
    let mut service = Service::new("vproxy runner egress".into(), app);
    match &settings.tls {
        Some(tls) => service
            .add_tls(
                &settings.listen_addr,
                tls.cert_file.to_str().context("cert_file must be UTF-8")?,
                tls.key_file.to_str().context("key_file must be UTF-8")?,
            )
            .context("runner egress TLS listener")?,
        None => service.add_tcp(&settings.listen_addr),
    }
    Ok((service, counters))
}

/// Shared state for the egress, worker and runner listener.
pub fn shared(loaded: config::Loaded, deps: Dependencies) -> Arc<fetch::Shared> {
    let limits = &loaded.config.limits;
    Arc::new(fetch::Shared {
        limits: limits::Limits::new(&loaded),
        staging: staging::Staging::new(
            deps.staging_store,
            &loaded.config.staging.prefix,
            limits.buffer_bytes_per_capture,
        ),
        uds_path: loaded.config.listen.uds_path.clone(),
        loaded,
        tickets: Default::default(),
        resolver: deps.resolver,
    })
}

/// `GET /readyz` (200 only when the broker is connected, no dependency pause is
/// active and the process is not draining) and `GET /metrics` (JSON counters).
struct Readiness(Handles);

#[async_trait]
impl ServeHttp for Readiness {
    async fn response(&self, session: &mut ServerSession) -> http::Response<Vec<u8>> {
        let path = session.req_header().uri.path().to_owned();
        let health = &self.0.health;
        let counters = &self.0.shared.limits.counters;
        let load = |c: &std::sync::atomic::AtomicU64| c.load(Ordering::Relaxed);
        let (status, body) = match path.as_str() {
            "/readyz" => {
                let paused = health
                    .paused()
                    .map(|(_, d)| format!("{d:?}").to_lowercase());
                let body = serde_json::json!({
                    "ready": health.ready(),
                    "broker_connected": health.broker_connected.load(Ordering::Relaxed),
                    "draining": health.draining.load(Ordering::Relaxed),
                    "paused_dependency": paused,
                });
                (if health.ready() { 200 } else { 503 }, body)
            }
            "/metrics" => (
                200,
                serde_json::json!({
                    "jobs_started": load(&counters.jobs_started),
                    "captures_staged": load(&counters.captures_staged),
                    "captures_reused": load(&counters.captures_reused),
                    "terminal_failures": load(&counters.terminal_failures),
                    "retries": load(&counters.retries),
                    "bytes_staged": load(&counters.bytes_staged),
                    "in_flight": load(&counters.in_flight),
                    "memory_available_bytes": self.0.shared.limits.memory_available(),
                    "outstanding_tickets": self.0.shared.tickets.outstanding(),
                }),
            ),
            _ => (404, serde_json::json!({"error": "not found"})),
        };
        http::Response::builder()
            .status(status)
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(serde_json::to_vec(&body).unwrap_or_default())
            .expect("static response")
    }
}

/// Live dependency check: staging write/read/delete and broker streams.
pub async fn check(loaded: config::Loaded, deps: Dependencies) -> Result<()> {
    let staging = staging::Staging::new(
        deps.staging_store,
        &loaded.config.staging.prefix,
        loaded.config.limits.buffer_bytes_per_capture,
    );
    staging
        .probe()
        .await
        .context("staging store probe failed")?;
    let shared = fetch::Shared {
        limits: limits::Limits::new(&loaded),
        staging,
        tickets: Default::default(),
        resolver: deps.resolver,
        uds_path: loaded.config.listen.uds_path.clone(),
        loaded,
    };
    let js = worker::connect(&shared).await?;
    let nats = &shared.loaded.config.nats;
    for subject in [
        &nats.work_subject,
        &nats.capture_subject,
        &nats.failure_subject,
    ] {
        worker::verify_stream(&js, subject).await?;
    }
    Ok(())
}

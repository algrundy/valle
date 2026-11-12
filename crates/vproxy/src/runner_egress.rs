//! Runner-facing egress: authenticated `CONNECT` tunnels scoped to one target,
//! plus the capture handoff for what the runner selected.
//!
//! Sact's Vhttp and Vbrowser runners use this listener as their only internet
//! egress. It is a Pingora service (a raw [`ServerApp`], because Pingora's HTTP
//! proxy answers `CONNECT` with 405), separate from the ticketed worker socket
//! in [`crate::egress`]. It is served over TLS; plaintext needs
//! `dangerous_local_test_mode`.
//!
//! Responsibilities are split deliberately:
//! - **vproxy** authenticates the runner, allows only the configured target's
//!   host (and its `redirect_hosts`) on the target's port, resolves the name
//!   itself, applies the forbidden-range check to every answer, and connects
//!   to the pinned address. A tunnel carries TLS end to end, so vproxy records
//!   only tunnel metadata.
//! - **The runner** enforces HTTP path policy and selects the response to keep
//!   (a page, or a download). It submits those exact bytes and their
//!   provenance with `POST /v1/captures`. vproxy re-checks the provenance
//!   against the same target policy, stages the bytes through the existing
//!   body/manifest flow, verifies the runner's SHA-256, and publishes the
//!   standard [`CaptureRef`] that vnet turns into a WARC record and a
//!   [`vcapture::capture::CaptureReceipt`].
use crate::{
    config::{RunnerEgressConfig, Scheme, TargetConfig},
    fetch::Shared,
    policy,
    resolve::{self, ResolveError},
    staging::ManifestCommit,
};
use anyhow::{Context, Result, ensure};
use async_nats::jetstream;
use async_trait::async_trait;
use base64::Engine;
use chrono::{DateTime, Utc};
use object_store::{ObjectStore, ObjectStoreExt, path::Path as ObjectPath};
use pingora::{apps::ServerApp, protocols::Stream, server::ShutdownWatch};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use vcapture::{
    capture::{CAPTURE_REF_SCHEMA_VERSION, CaptureReceipt, CaptureRef, HeaderField, IndexEntry},
    page::{PageMethod, PageWork},
};

const MAX_HEAD_BYTES: usize = 16 * 1024;
const MIN_TOKEN_CHARS: usize = 16;
/// Basic-auth user name a runner presents (Chromium only sends Basic).
pub const RUNNER_USER: &str = "runner";
/// Submission endpoint on the runner listener.
pub const CAPTURES_PATH: &str = "/v1/captures";
/// Request header carrying base64 (standard) JSON [`RunnerSubmission`].
pub const PROVENANCE_HEADER: &str = "valle-capture-provenance";
pub const SUBMISSION_SCHEMA_VERSION: u32 = 1;
const RECEIPT_HEADER: &str = "valle-capture-receipt";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunnerLookup {
    observation_key: String,
    job_path: String,
}

#[derive(Serialize)]
struct ArchivedCapture<'a> {
    receipt: CaptureReceipt,
    status: u16,
    final_url: &'a str,
    fetched_at: DateTime<Utc>,
    content_type: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct TunnelCounters {
    pub opened: AtomicU64,
    pub unauthenticated: AtomicU64,
    pub denied: AtomicU64,
    pub failed: AtomicU64,
    pub bytes_from_runner: AtomicU64,
    pub bytes_from_origin: AtomicU64,
    pub submissions_staged: AtomicU64,
    pub submissions_replayed: AtomicU64,
    pub submissions_rejected: AtomicU64,
}

/// What the runner observed for the response it selected. The bytes travel as
/// the request body; nothing here is trusted beyond what policy re-checks.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerSubmission {
    pub schema_version: u32,
    /// The acquisition: which scheduled observation of which job path.
    pub observation_key: String,
    /// Origin-relative path of the runner job (the page it was told to load).
    pub job_path: String,
    /// URL whose response was selected (e.g. the download URL).
    pub requested_url: String,
    /// Final URL of that response.
    pub effective_url: String,
    pub status: u16,
    pub response_headers: Vec<HeaderField>,
    pub fetched_at: DateTime<Utc>,
    #[serde(default)]
    pub remote_ip: Option<String>,
    /// SHA-256 (lowercase hex) of the body the runner captured.
    pub sha256: String,
}

/// Stable identity for one runner acquisition. The domain tag keeps it apart
/// from vdupe-admitted page fetches, which use `vdupe.page.v1`.
pub fn acquisition_fetch_key(
    namespace: &str,
    alias: &str,
    settings: &RunnerEgressConfig,
    observation_key: &str,
    job_path: &str,
) -> Result<String> {
    let bytes = serde_json::to_vec(&(
        "vproxy.runner.v1",
        namespace,
        alias,
        PageMethod::Get,
        job_path,
        &settings.user_agent_profile,
        &settings.capture_policy,
        &settings.template,
        observation_key,
    ))?;
    Ok(blake3::hash(&bytes).to_hex().to_string())
}

pub struct RunnerEgress {
    shared: Arc<Shared>,
    settings: RunnerEgressConfig,
    target: TargetConfig,
    allowed_hosts: Vec<String>,
    archive_store: Option<Arc<dyn ObjectStore>>,
    /// Exact credential values accepted (Bearer and Basic forms).
    accepted: Vec<Vec<u8>>,
    jetstream: tokio::sync::OnceCell<jetstream::Context>,
    pub counters: Arc<TunnelCounters>,
}

type Refusal = (&'static str, String);

fn refuse(status: &'static str, why: impl Into<String>) -> Refusal {
    (status, why.into())
}

impl RunnerEgress {
    pub fn new(shared: Arc<Shared>) -> Result<Self> {
        let loaded = &shared.loaded;
        let settings = loaded
            .config
            .listen
            .runner_egress
            .clone()
            .context("listen.runner_egress is not configured")?;
        let target = loaded
            .config
            .targets
            .get(&settings.target)
            .context("runner_egress.target is not a configured target")?
            .clone();
        ensure!(
            target.scheme == Scheme::Https,
            "runner_egress tunnels only https targets"
        );
        ensure!(
            loaded.templates.contains_key(&settings.template),
            "runner_egress.template is not a configured template"
        );
        let token = crate::config::read_private(&settings.token_file, "runner egress token")?;
        ensure!(
            token.len() >= MIN_TOKEN_CHARS && token.bytes().all(|b| b.is_ascii_graphic()),
            "runner egress token must be at least {MIN_TOKEN_CHARS} printable characters"
        );
        let basic =
            base64::engine::general_purpose::STANDARD.encode(format!("{RUNNER_USER}:{token}"));
        let mut allowed_hosts = vec![target.host.clone()];
        allowed_hosts.extend(target.redirect_hosts.iter().cloned());
        let archive_store = settings.archive_index.as_ref()
            .map(|index| crate::staging::open_store(&index.url))
            .transpose()?;
        Ok(Self {
            archive_store,
            shared,
            settings,
            target,
            allowed_hosts,
            accepted: vec![
                format!("Bearer {token}").into_bytes(),
                format!("Basic {basic}").into_bytes(),
            ],
            jetstream: tokio::sync::OnceCell::new(),
            counters: Arc::default(),
        })
    }

    fn alias(&self) -> &str {
        &self.settings.target
    }

    fn authenticated(&self, value: Option<&[u8]>) -> bool {
        value.is_some_and(|v| self.accepted.iter().any(|a| constant_time_eq(a, v)))
    }

    async fn handle(&self, session: &mut Stream, shutdown: &ShutdownWatch) -> Result<(), String> {
        let mut buffer = Vec::with_capacity(1024);
        let head_end = match tokio::time::timeout(
            self.target.timeouts.header(),
            read_head(session, &mut buffer),
        )
        .await
        {
            Ok(Some(end)) => end,
            _ => return Err("no request head".into()),
        };
        let mut headers = [httparse::EMPTY_HEADER; 48];
        let mut request = httparse::Request::new(&mut headers);
        if !matches!(
            request.parse(&buffer[..head_end]),
            Ok(httparse::Status::Complete(_))
        ) {
            return reply(session, "400 Bad Request", "", b"").await;
        }
        let header = |name: &str| {
            request
                .headers
                .iter()
                .find(|h| h.name.eq_ignore_ascii_case(name))
                .map(|h| h.value)
        };
        match (request.method, request.path) {
            (Some("CONNECT"), Some(authority)) => {
                let authority = authority.to_owned();
                let authorization = header("proxy-authorization").map(<[u8]>::to_vec);
                let leftover = buffer[head_end..].to_vec();
                self.tunnel(session, &authority, authorization.as_deref(), leftover, shutdown)
                    .await
            }
            (Some("GET"), Some(CAPTURES_PATH)) => {
                if !self.authenticated(header("authorization")) {
                    return reply(session, "401 Unauthorized", "", b"").await;
                }
                let lookup = header(PROVENANCE_HEADER).map(<[u8]>::to_vec);
                match self.archived(lookup).await {
                    Ok((meta, body)) => reply(session, "200 OK", &meta, &body).await,
                    Err((status, _)) => reply(session, status, "", b"").await,
                }
            }
            (Some("POST"), Some(CAPTURES_PATH)) => {
                if !self.authenticated(header("authorization")) {
                    self.counters.unauthenticated.fetch_add(1, Ordering::Relaxed);
                    return reply(session, "401 Unauthorized", "", b"").await;
                }
                let provenance = header(PROVENANCE_HEADER).map(<[u8]>::to_vec);
                let length = header("content-length")
                    .and_then(|v| std::str::from_utf8(v).ok())
                    .and_then(|v| v.trim().parse::<u64>().ok());
                let leftover = buffer[head_end..].to_vec();
                match self.submit(session, provenance, length, leftover).await {
                    Ok((status, capture)) => {
                        let body = serde_json::to_vec(&capture).unwrap_or_default();
                        let _ = reply(session, status, "content-type: application/json\r\n", &body)
                            .await;
                        Ok(())
                    }
                    Err((status, why)) => {
                        self.counters.submissions_rejected.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!(target_alias = %self.alias(), %why, "runner capture rejected");
                        let body = serde_json::to_vec(&serde_json::json!({"error": why}))
                            .unwrap_or_default();
                        reply(session, status, "content-type: application/json\r\n", &body).await
                    }
                }
            }
            _ => {
                self.counters.denied.fetch_add(1, Ordering::Relaxed);
                reply(session, "405 Method Not Allowed", "", b"").await
            }
        }
    }

    async fn tunnel(
        &self,
        session: &mut Stream,
        authority: &str,
        authorization: Option<&[u8]>,
        leftover: Vec<u8>,
        shutdown: &ShutdownWatch,
    ) -> Result<(), String> {
        if !self.authenticated(authorization) {
            self.counters.unauthenticated.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(target_alias = %self.alias(), "runner egress: unauthenticated CONNECT");
            return reply(
                session,
                "407 Proxy Authentication Required",
                "proxy-authenticate: Basic realm=\"vproxy-runner\"\r\n",
                b"",
            )
            .await;
        }
        let Some((host, port)) = authority
            .rsplit_once(':')
            .and_then(|(h, p)| Some((h.to_ascii_lowercase(), p.parse::<u16>().ok()?)))
        else {
            return reply(session, "400 Bad Request", "", b"").await;
        };
        if port != self.target.port || !self.allowed_hosts.iter().any(|h| *h == host) {
            self.counters.denied.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(target_alias = %self.alias(), %host, port, "runner egress: destination not allowed");
            return reply(session, "403 Forbidden", "", b"").await;
        }
        let addr = match resolve::select_destination(
            &*self.shared.resolver,
            &self.target,
            &host,
            port,
        )
        .await
        {
            Ok(addr) => addr,
            Err(ResolveError::Denied(reason)) => {
                self.counters.denied.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(target_alias = %self.alias(), %reason, "runner egress: destination denied");
                return reply(session, "403 Forbidden", "", b"").await;
            }
            Err(ResolveError::Unavailable(reason)) => {
                self.counters.failed.fetch_add(1, Ordering::Relaxed);
                tracing::warn!(target_alias = %self.alias(), %reason, "runner egress: resolution failed");
                return reply(session, "502 Bad Gateway", "", b"").await;
            }
        };
        let mut upstream = match tokio::time::timeout(
            self.target.timeouts.connect(),
            tokio::net::TcpStream::connect(addr),
        )
        .await
        {
            Ok(Ok(stream)) => stream,
            _ => {
                self.counters.failed.fetch_add(1, Ordering::Relaxed);
                return reply(session, "502 Bad Gateway", "", b"").await;
            }
        };
        session
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .map_err(|_| "runner went away")?;
        session.flush().await.map_err(|_| "runner went away")?;
        self.counters.opened.fetch_add(1, Ordering::Relaxed);
        tracing::info!(target_alias = %self.alias(), %host, port, "runner egress: tunnel opened");
        if !leftover.is_empty() {
            upstream
                .write_all(&leftover)
                .await
                .map_err(|_| "origin went away")?;
        }
        // A tunnel ends on close, the target's total timeout, or shutdown.
        let mut shutdown = shutdown.clone();
        let copy = tokio::time::timeout(
            self.target.timeouts.total(),
            tokio::io::copy_bidirectional(session, &mut upstream),
        );
        tokio::select! {
            copied = copy => {
                if let Ok(Ok((up, down))) = copied {
                    self.counters.bytes_from_runner.fetch_add(up, Ordering::Relaxed);
                    self.counters.bytes_from_origin.fetch_add(down, Ordering::Relaxed);
                }
            }
            _ = shutdown.wait_for(|stopping| *stopping) => {}
        }
        Ok(())
    }

    /// Checks a URL the runner reports against the tunnel's own policy.
    fn checked_url(&self, value: &str, label: &str) -> Result<url::Url, Refusal> {
        let url = url::Url::parse(value).map_err(|_| refuse("422 Unprocessable Entity", format!("{label} is not a URL")))?;
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        let ok = url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.port_or_known_default() == Some(self.target.port)
            && self.allowed_hosts.iter().any(|h| *h == host)
            && policy::path_allowed(&self.target, url.path());
        if ok {
            Ok(url)
        } else {
            Err(refuse("403 Forbidden", format!("{label} is outside the target policy")))
        }
    }

    fn capture_id(&self, observation_key: &str, job_path: &str) -> Result<(String, String), Refusal> {
        if observation_key.is_empty()
            || observation_key.len() > 256
            || !observation_key.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(refuse("400 Bad Request", "invalid observation key"));
        }
        if !job_path.starts_with('/')
            || !policy::path_allowed(&self.target, job_path.split('?').next().unwrap_or(""))
        {
            return Err(refuse("403 Forbidden", "job path is outside the target policy"));
        }
        let fetch_key = acquisition_fetch_key(
            &self.shared.loaded.config.namespace, self.alias(), &self.settings, observation_key, job_path,
        ).map_err(|e| refuse("500 Internal Server Error", e.to_string()))?;
        let capture_id = vcapture::page::capture_id(&fetch_key)
            .map_err(|e| refuse("500 Internal Server Error", e.to_string()))?;
        Ok((fetch_key, capture_id))
    }

    async fn archived(&self, lookup: Option<Vec<u8>>) -> Result<(String, bytes::Bytes), Refusal> {
        let (Some(config), Some(store)) = (&self.settings.archive_index, &self.archive_store) else {
            return Err(refuse("503 Service Unavailable", "archive index unavailable"));
        };
        let lookup: RunnerLookup = lookup
            .and_then(|v| base64::engine::general_purpose::STANDARD.decode(v).ok())
            .and_then(|v| serde_json::from_slice(&v).ok())
            .ok_or_else(|| refuse("400 Bad Request", "invalid capture lookup"))?;
        let (fetch_key, capture_id) = self.capture_id(&lookup.observation_key, &lookup.job_path)?;
        let staging = &self.shared.staging;
        let capture = staging.existing_manifest(&capture_id).await
            .map_err(|_| refuse("503 Service Unavailable", "staging unavailable"))?
            .ok_or_else(|| refuse("404 Not Found", "no staged capture"))?;
        let prefix = config.prefix.trim_matches('/');
        let key = format!("{prefix}/{capture_id}.json");
        let index = match store.get(&ObjectPath::from(key.as_str())).await {
            Ok(result) => result.bytes().await
                .map_err(|_| refuse("503 Service Unavailable", "archive index unavailable"))?,
            Err(object_store::Error::NotFound { .. }) => {
                // Recovers a crash after staging the manifest and before enqueueing it.
                self.publish(&capture).await?;
                return Err(refuse("202 Accepted", "waiting for archive"));
            }
            Err(_) => return Err(refuse("503 Service Unavailable", "archive index unavailable")),
        };
        let entry: IndexEntry = serde_json::from_slice(&index)
            .map_err(|_| refuse("503 Service Unavailable", "archive index unreadable"))?;
        let receipt = entry.receipt(&key);
        if entry.schema_version != 1 || receipt.validate().is_err() || receipt.capture_id != capture_id
            || receipt.fetch_key != fetch_key || receipt.namespace != capture.namespace
            || receipt.attempt_id != capture.attempt_id || receipt.job_id != capture.job_id
            || !entry.same_bytes(&capture)
            || capture.body.size > self.shared.loaded.config.capture_policies[&self.settings.capture_policy].max_response_bytes as u64
        {
            return Err(refuse("503 Service Unavailable", "archive receipt does not match staged capture"));
        }
        let body = staging.read_verified_body(&capture).await
            .map_err(|_| refuse("503 Service Unavailable", "cannot read verified capture"))?;
        let metadata = serde_json::to_vec(&ArchivedCapture {
            receipt,
            status: capture.status,
            final_url: &capture.effective_url,
            fetched_at: capture.fetched_at,
            content_type: capture.content_type.as_deref(),
        }).map_err(|_| refuse("500 Internal Server Error", "cannot encode archive receipt"))?;
        let metadata = base64::engine::general_purpose::STANDARD.encode(metadata);
        Ok((format!("content-type: application/octet-stream\r\n{RECEIPT_HEADER}: {metadata}\r\n"), body))
    }

    async fn submit(
        &self,
        session: &mut Stream,
        provenance: Option<Vec<u8>>,
        length: Option<u64>,
        leftover: Vec<u8>,
    ) -> Result<(&'static str, CaptureRef), Refusal> {
        let loaded = &self.shared.loaded;
        let capture_policy = loaded
            .config
            .capture_policies
            .get(&self.settings.capture_policy)
            .ok_or_else(|| refuse("500 Internal Server Error", "capture policy missing"))?;
        let submission: RunnerSubmission = provenance
            .and_then(|v| base64::engine::general_purpose::STANDARD.decode(v).ok())
            .and_then(|v| serde_json::from_slice(&v).ok())
            .ok_or_else(|| refuse("400 Bad Request", "missing or invalid provenance"))?;
        if submission.schema_version != SUBMISSION_SCHEMA_VERSION {
            return Err(refuse("400 Bad Request", "unsupported submission schema"));
        }
        let (fetch_key, capture_id) = self.capture_id(&submission.observation_key, &submission.job_path)?;
        vcapture::validate_hex64("sha256", &submission.sha256)
            .map_err(|e| refuse("400 Bad Request", e.to_string()))?;
        let requested = self.checked_url(&submission.requested_url, "requested_url")?;
        let effective = self.checked_url(&submission.effective_url, "effective_url")?;
        if !policy::status_captured(capture_policy, submission.status) {
            return Err(refuse("422 Unprocessable Entity", "status is not captured by policy"));
        }
        let raw_headers: Vec<(String, Vec<u8>)> = submission
            .response_headers
            .iter()
            .map(|HeaderField(n, v)| (n.clone(), v.as_bytes().to_vec()))
            .collect();
        let content_type = policy::header(&raw_headers, "content-type").map(vcapture::latin1_decode);
        if !policy::content_type_allowed(capture_policy, content_type.as_deref()) {
            return Err(refuse("422 Unprocessable Entity", "content type is not captured by policy"));
        }
        let length = length.ok_or_else(|| refuse("411 Length Required", "content-length required"))?;
        if length > capture_policy.max_response_bytes as u64 {
            return Err(refuse("413 Content Too Large", "body exceeds capture policy"));
        }

        let staging = &self.shared.staging;

        // Same acquisition already committed: republish, never restage.
        if let Some(existing) = staging
            .existing_manifest(&capture_id)
            .await
            .map_err(|_| refuse("503 Service Unavailable", "staging unavailable"))?
        {
            if existing.body.sha256 != submission.sha256 {
                return Err(refuse("409 Conflict", "acquisition already captured with different bytes"));
            }
            self.publish(&existing).await?;
            self.counters.submissions_replayed.fetch_add(1, Ordering::Relaxed);
            return Ok(("200 OK", existing));
        }

        let attempt_id = uuid::Uuid::now_v7().simple().to_string();
        let mut writer = staging.body_writer(&capture_id, &attempt_id);
        let mut received = 0u64;
        let mut pending = leftover;
        loop {
            if !pending.is_empty() {
                received += pending.len() as u64;
                if received > length {
                    writer.abort().await;
                    return Err(refuse("400 Bad Request", "body longer than content-length"));
                }
                if writer.write(&pending).await.is_err() {
                    writer.abort().await;
                    return Err(refuse("503 Service Unavailable", "staging write failed"));
                }
                pending.clear();
            }
            if received == length {
                break;
            }
            let mut chunk = vec![0u8; 64 * 1024];
            let n = match tokio::time::timeout(self.target.timeouts.idle(), session.read(&mut chunk)).await {
                Ok(Ok(n)) if n > 0 => n,
                _ => {
                    writer.abort().await;
                    return Err(refuse("400 Bad Request", "body truncated"));
                }
            };
            chunk.truncate(n);
            pending = chunk;
        }
        let key = writer.key().to_owned();
        let staged = writer
            .finish()
            .await
            .map_err(|_| refuse("503 Service Unavailable", "staging commit failed"))?;
        if staged.sha256 != submission.sha256 {
            staging.discard(&key).await;
            return Err(refuse("422 Unprocessable Entity", "body does not match the submitted sha256"));
        }
        let secrets = loaded.secret_values();
        let (response_headers, redacted_headers) = policy::record_headers(&raw_headers, &secrets);
        let capture = CaptureRef {
            schema_version: CAPTURE_REF_SCHEMA_VERSION,
            capture_id: capture_id.clone(),
            job_id: PageWork::job_id_for(&fetch_key, 1),
            fetch_key,
            attempt_id,
            namespace: loaded.config.namespace.clone(),
            target: self.alias().to_owned(),
            method: PageMethod::Get,
            user_agent_profile: self.settings.user_agent_profile.clone(),
            capture_policy: self.settings.capture_policy.clone(),
            template: self.settings.template.clone(),
            requested_url: requested.to_string(),
            effective_url: effective.to_string(),
            redirects: Vec::new(),
            fetched_at: submission.fetched_at,
            remote_ip: submission.remote_ip.clone(),
            protocol: "HTTP/1.1".into(),
            status: submission.status,
            content_type: content_type.filter(|_| !redacted_headers.contains(&"content-type".to_owned())),
            content_encoding: policy::header(&raw_headers, "content-encoding").map(vcapture::latin1_decode),
            response_headers,
            redacted_headers,
            body: staged,
            evidence_required: true,
        };
        if let Err(error) = capture.validate() {
            staging.discard(&key).await;
            return Err(refuse("422 Unprocessable Entity", format!("provenance rejected: {error}")));
        }
        let capture = match staging.commit_manifest(&capture).await {
            Ok(ManifestCommit::Committed) => capture,
            Ok(ManifestCommit::AlreadyCommitted(existing)) => {
                staging.discard(&key).await;
                if existing.body.sha256 != submission.sha256 {
                    return Err(refuse("409 Conflict", "acquisition already captured with different bytes"));
                }
                *existing
            }
            Err(_) => {
                staging.discard(&key).await;
                return Err(refuse("503 Service Unavailable", "manifest commit failed"));
            }
        };
        self.publish(&capture).await?;
        self.counters.submissions_staged.fetch_add(1, Ordering::Relaxed);
        tracing::info!(target_alias = %self.alias(), capture_id = %capture.capture_id, "runner capture staged");
        Ok(("202 Accepted", capture))
    }

    async fn publish(&self, capture: &CaptureRef) -> Result<(), Refusal> {
        let js = self
            .jetstream
            .get_or_try_init(|| crate::worker::connect(&self.shared))
            .await
            .map_err(|_| refuse("503 Service Unavailable", "broker unavailable"))?;
        crate::worker::publish_capture(&self.shared, js, capture)
            .await
            .map_err(|_| refuse("503 Service Unavailable", "capture reference not persisted"))
    }
}

#[async_trait]
impl ServerApp for RunnerEgress {
    async fn process_new(self: &Arc<Self>, mut session: Stream, shutdown: &ShutdownWatch) -> Option<Stream> {
        if let Err(reason) = self.handle(&mut session, shutdown).await {
            tracing::debug!(target_alias = %self.alias(), reason, "runner egress connection ended");
        }
        None // a tunnel, a submission or a refusal always consumes the connection
    }
}

/// Reads until the end of the request head; returns the offset after `\r\n\r\n`.
async fn read_head(session: &mut Stream, buffer: &mut Vec<u8>) -> Option<usize> {
    loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            return Some(end + 4);
        }
        if buffer.len() >= MAX_HEAD_BYTES {
            return None;
        }
        let mut chunk = [0u8; 1024];
        let n = session.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..n]);
    }
}

async fn reply(session: &mut Stream, status: &str, extra: &str, body: &[u8]) -> Result<(), String> {
    let head = format!(
        "HTTP/1.1 {status}\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = session.write_all(head.as_bytes()).await;
    let _ = session.write_all(body).await;
    let _ = session.flush().await;
    if status.starts_with('2') {
        Ok(())
    } else {
        Err(format!("refused: {status}"))
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

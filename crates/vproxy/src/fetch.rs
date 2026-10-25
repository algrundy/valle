//! Executes one admitted page fetch through the Pingora egress service and
//! streams the final representation into staging.
use crate::{
    config::{CapturePolicy, Loaded, TargetConfig, UserAgentProfile},
    egress::{EgressFailure, HopObservation, HopPlan, TICKET_HEADER, Tickets},
    limits::Limits,
    policy::{self, HopUrl},
    resolve::{ResolveError, Resolver, select_destination},
    staging::{ManifestCommit, Staging},
};
use bytes::Bytes;
use chrono::Utc;
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::TokioIo;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};
use tokio_util::sync::CancellationToken;
use vcapture::{
    capture::{CAPTURE_REF_SCHEMA_VERSION, CaptureRef, FailureCode, RedirectHop},
    instructions::InstructionLimits,
    page::{PageMethod, PageWork},
};

/// Largest redirect / throttling body drained so the pooled connection survives.
const DRAIN_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dependency {
    Storage,
    Broker,
}

#[derive(Debug)]
pub enum JobError {
    /// Will not succeed without operator action.
    Terminal(FailureCode, String),
    /// Transient; redeliver after `delay`. Becomes `exhausted` when the
    /// policy's attempt budget runs out.
    Retry {
        delay: Duration,
        reason: String,
        exhausted: FailureCode,
        dependency: Option<Dependency>,
    },
    /// Shutdown drain expired; redeliver promptly without spending an attempt budget.
    Cancelled,
}

impl JobError {
    fn retry(delay: Duration, reason: impl Into<String>) -> Self {
        Self::Retry {
            delay,
            reason: reason.into(),
            exhausted: FailureCode::RetriesExhausted,
            dependency: None,
        }
    }
    fn terminal(code: FailureCode, detail: impl Into<String>) -> Self {
        Self::Terminal(code, detail.into())
    }
}

/// Everything shared by concurrently running jobs.
pub struct Shared {
    pub loaded: Loaded,
    pub limits: Limits,
    pub tickets: Arc<Tickets>,
    pub staging: Staging,
    pub resolver: Arc<dyn Resolver>,
    pub uds_path: PathBuf,
}

pub struct JobContext<'a> {
    pub work: &'a PageWork,
    pub target: &'a TargetConfig,
    pub profile: &'a UserAgentProfile,
    pub policy: &'a CapturePolicy,
    pub attempt_id: String,
    /// 1-based JetStream delivery count.
    pub attempt: u64,
    pub cancel: CancellationToken,
}

pub fn backoff(policy: &CapturePolicy, attempt: u64) -> Duration {
    let exponent = attempt.saturating_sub(1).min(16) as u32;
    let base = Duration::from_millis(policy.backoff_base_ms.saturating_mul(1 << exponent));
    let cap = Duration::from_secs(policy.retry_after_cap_seconds);
    // Up to 25% jitter so synchronized failures do not retry in lockstep.
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let jitter = base.mul_f64(f64::from(nanos % 250) / 1000.0);
    (base + jitter).min(cap)
}

struct HopResponse {
    parts: http::response::Parts,
    body: hyper::body::Incoming,
    observation: Arc<Mutex<HopObservation>>,
    received_at: chrono::DateTime<Utc>,
}

pub struct Fetcher {
    pub shared: Arc<Shared>,
}

impl Fetcher {
    fn deadline_error(&self) -> JobError {
        JobError::retry(Duration::from_secs(1), "job deadline exceeded")
    }

    fn classify(&self, ctx: &JobContext<'_>, failure: Option<EgressFailure>) -> JobError {
        let delay = backoff(ctx.policy, ctx.attempt);
        match failure {
            Some(EgressFailure::TooLarge) => JobError::terminal(
                FailureCode::ResponseTooLarge,
                "response exceeds the capture policy byte limit",
            ),
            Some(EgressFailure::CertificateInvalid) => JobError::terminal(
                FailureCode::DestinationDenied,
                "upstream TLS certificate failed verification",
            ),
            Some(EgressFailure::TlsHandshake) => JobError::retry(delay, "TLS handshake failed"),
            Some(EgressFailure::ConnectTimeout) => JobError::retry(delay, "connect timed out"),
            Some(EgressFailure::Connect) => JobError::retry(delay, "connect failed"),
            Some(EgressFailure::ReadTimeout) => JobError::retry(delay, "upstream read timed out"),
            Some(EgressFailure::Upstream(kind)) => {
                JobError::retry(delay, format!("upstream error: {kind}"))
            }
            None => JobError::retry(delay, "egress proxy error"),
        }
    }

    /// Like [`Self::classify`], but a failure after Pingora saw the upstream
    /// response head means the body was cut short: exhausted as `Truncated`.
    fn classify_hop(
        &self,
        ctx: &JobContext<'_>,
        status: Option<u16>,
        failure: Option<EgressFailure>,
    ) -> JobError {
        let mut error = self.classify(ctx, failure);
        if status.is_some()
            && let JobError::Retry { exhausted, .. } = &mut error
        {
            *exhausted = FailureCode::Truncated;
        }
        error
    }

    async fn exchange(
        &self,
        ctx: &JobContext<'_>,
        plan: HopPlan,
        deadline: Instant,
    ) -> Result<HopResponse, JobError> {
        let observation = plan.observation.clone();
        // The downstream method must match the upstream one so Pingora frames
        // the response correctly (a HEAD response has no body).
        let method = match plan.method {
            PageMethod::Get => http::Method::GET,
            PageMethod::Head => http::Method::HEAD,
        };
        let head_budget = plan.timeouts.connect() + plan.timeouts.tls() + plan.timeouts.header();
        let ticket = self.shared.tickets.issue(plan);
        let stream = match tokio::net::UnixStream::connect(&self.shared.uds_path).await {
            Ok(stream) => stream,
            Err(_) => {
                self.shared.tickets.revoke(&ticket);
                return Err(JobError::retry(
                    Duration::from_secs(2),
                    "egress socket unavailable",
                ));
            }
        };
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|_| JobError::retry(Duration::from_secs(2), "egress handshake failed"))?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let request = http::Request::builder()
            .method(method)
            .uri("/")
            .header(http::header::HOST, "vproxy.internal")
            .header(TICKET_HEADER, ticket.as_str())
            .body(Empty::<Bytes>::new())
            .expect("static request");
        let remaining = deadline.saturating_duration_since(Instant::now());
        let response = tokio::select! {
            _ = ctx.cancel.cancelled() => { self.shared.tickets.revoke(&ticket); return Err(JobError::Cancelled) }
            response = tokio::time::timeout(head_budget.min(remaining), sender.send_request(request)) => response,
        };
        let response = match response {
            Ok(Ok(response)) => response,
            Ok(Err(_)) => {
                self.shared.tickets.revoke(&ticket);
                let (status, failure) = {
                    let o = observation.lock().unwrap();
                    (o.status, o.failure.clone())
                };
                return Err(self.classify_hop(ctx, status, failure));
            }
            Err(_) => {
                self.shared.tickets.revoke(&ticket);
                if Instant::now() >= deadline {
                    return Err(self.deadline_error());
                }
                return Err(JobError::retry(
                    backoff(ctx.policy, ctx.attempt),
                    "response header timed out",
                ));
            }
        };
        let received_at = Utc::now();
        let (parts, body) = response.into_parts();
        let (upstream_status, failure) = {
            let o = observation.lock().unwrap();
            (o.status, o.failure.clone())
        };
        if failure.is_some() || upstream_status.is_none() {
            // Pingora answered itself (403 ticket refusal / 502 egress failure).
            return Err(self.classify_hop(ctx, upstream_status, failure));
        }
        Ok(HopResponse {
            parts,
            body,
            observation,
            received_at,
        })
    }

    fn plan(
        &self,
        ctx: &JobContext<'_>,
        url: &HopUrl,
        destination: std::net::SocketAddr,
    ) -> Result<HopPlan, JobError> {
        let mut headers = Vec::new();
        let header = |name: http::HeaderName, value: &str| {
            http::HeaderValue::from_str(value)
                .map(|v| (name, v))
                .map_err(|_| {
                    JobError::terminal(
                        FailureCode::UnknownUserAgentProfile,
                        "invalid profile header",
                    )
                })
        };
        headers.push(header(http::header::USER_AGENT, &ctx.profile.user_agent)?);
        if let Some(accept) = &ctx.profile.accept {
            headers.push(header(http::header::ACCEPT, accept)?);
        }
        if let Some(language) = &ctx.profile.accept_language {
            headers.push(header(http::header::ACCEPT_LANGUAGE, language)?);
        }
        headers.push(header(
            http::header::ACCEPT_ENCODING,
            ctx.profile.accept_encoding.as_deref().unwrap_or("identity"),
        )?);
        // Credentials go only to the target's own origin, never a redirect host.
        if url.host == ctx.target.host
            && let Some(alias) = &ctx.target.credential
        {
            let credential = &self.shared.loaded.credentials[alias];
            let value = credential.header_value().map_err(|_| {
                JobError::terminal(FailureCode::NotAuthorized, "credential alias unusable")
            })?;
            headers.push((credential.header.clone(), value));
        }
        Ok(HopPlan {
            url: url.clone(),
            method: ctx.work.job.method,
            destination,
            headers,
            timeouts: ctx.target.timeouts,
            max_bytes: ctx.policy.max_response_bytes,
            ca: self
                .shared
                .loaded
                .test_cas
                .get(&ctx.work.job.target)
                .cloned(),
            observation: Arc::new(Mutex::new(HopObservation::default())),
        })
    }

    async fn drain(body: &mut hyper::body::Incoming, idle: Duration) {
        let mut total = 0;
        while total < DRAIN_LIMIT {
            match tokio::time::timeout(idle, body.frame()).await {
                Ok(Some(Ok(frame))) => total += frame.data_ref().map_or(0, |d| d.len()),
                _ => break,
            }
        }
    }

    pub async fn fetch_page(
        &self,
        ctx: &JobContext<'_>,
        limits: InstructionLimits,
    ) -> Result<CaptureRef, JobError> {
        let job = &ctx.work.job;
        if !ctx.target.allowed_methods.contains(&job.method) {
            return Err(JobError::terminal(
                FailureCode::NotAuthorized,
                "method not allowed for target",
            ));
        }
        let requested = policy::requested_url(ctx.target, &job.path)
            .map_err(|denied| JobError::terminal(FailureCode::PathDenied, denied.0))?;
        let budget = ctx
            .target
            .timeouts
            .total()
            .min(Duration::from_millis(limits.max_duration_ms));
        let deadline = Instant::now() + budget;
        let max_bytes = ctx.policy.max_response_bytes.min(limits.max_total_bytes);
        let mut url = requested.clone();
        let mut redirects: Vec<RedirectHop> = Vec::new();
        let limiter = &self.shared.limits.targets[&job.target];

        let (mut response, final_url) = loop {
            if redirects.len() as u32 >= limits.max_fetches {
                return Err(JobError::terminal(
                    FailureCode::TooManyRedirects,
                    "instruction fetch limit reached",
                ));
            }
            let destination = select_destination(
                self.shared.resolver.as_ref(),
                ctx.target,
                &url.host,
                url.port,
            )
            .await
            .map_err(|error| match error {
                ResolveError::Denied(reason) => {
                    JobError::terminal(FailureCode::DestinationDenied, reason)
                }
                ResolveError::Unavailable(reason) => {
                    JobError::retry(backoff(ctx.policy, ctx.attempt), reason)
                }
            })?;
            let plan = self.plan(ctx, &url, destination)?;
            let mut response = self.exchange(ctx, plan, deadline).await?;
            let status = response.parts.status.as_u16();
            let location = response.parts.headers.get(http::header::LOCATION).cloned();
            if (300..400).contains(&status)
                && status != 304
                && ctx.policy.follow_redirects
                && location.is_some()
            {
                if redirects.len() >= usize::from(ctx.target.max_redirects) {
                    return Err(JobError::terminal(
                        FailureCode::TooManyRedirects,
                        "redirect limit reached",
                    ));
                }
                let location = location
                    .and_then(|v| v.to_str().ok().map(str::to_owned))
                    .ok_or_else(|| {
                        JobError::terminal(FailureCode::RedirectDenied, "non-ASCII Location header")
                    })?;
                let next = policy::resolve_redirect(&url, &location, ctx.target)
                    .map_err(|denied| JobError::terminal(FailureCode::RedirectDenied, denied.0))?;
                Self::drain(&mut response.body, ctx.target.timeouts.idle()).await;
                redirects.push(RedirectHop {
                    url: url.to_url_string(),
                    status,
                });
                url = next;
                continue;
            }
            if status == 429 || status == 503 {
                let hinted =
                    policy::header(&response.observation.lock().unwrap().headers, "retry-after")
                        .and_then(|v| policy::retry_after(v, SystemTime::now()));
                let cap = Duration::from_secs(ctx.policy.retry_after_cap_seconds);
                let delay = hinted
                    .unwrap_or_else(|| backoff(ctx.policy, ctx.attempt))
                    .clamp(Duration::from_secs(1), cap);
                limiter.cool_down(delay);
                Self::drain(&mut response.body, ctx.target.timeouts.idle()).await;
                return Err(JobError::retry(
                    delay,
                    format!("provider throttled with {status}"),
                ));
            }
            if (500..600).contains(&status) && !policy::status_captured(ctx.policy, status) {
                return Err(JobError::retry(
                    backoff(ctx.policy, ctx.attempt),
                    format!("upstream {status}"),
                ));
            }
            break (response, url);
        };

        let status = response.parts.status.as_u16();
        if !policy::status_captured(ctx.policy, status) {
            return Err(JobError::terminal(
                FailureCode::StatusNotCaptured,
                format!("status {status} is not captured by policy"),
            ));
        }
        let upstream_headers = response.observation.lock().unwrap().headers.clone();
        let content_type =
            policy::header(&upstream_headers, "content-type").map(vcapture::latin1_decode);
        let bodiless = job.method == PageMethod::Head || status == 204 || status == 304;
        if !bodiless && !policy::content_type_allowed(ctx.policy, content_type.as_deref()) {
            return Err(JobError::terminal(
                FailureCode::ContentTypeDenied,
                format!(
                    "content type {} is not captured by policy",
                    content_type
                        .as_deref()
                        .map(policy::media_type)
                        .unwrap_or_else(|| "(none)".into())
                ),
            ));
        }

        // Recorded headers and staged bytes must describe the same bytes.
        let declared = policy::header(&upstream_headers, "content-length")
            .and_then(|v| std::str::from_utf8(v).ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|_| !bodiless);
        // Reserve what this capture can actually buffer: its declared length
        // (enforced below) or, if unknown, one full part.
        let part = self.shared.loaded.config.limits.buffer_bytes_per_capture;
        let reserve = declared
            .map_or(part, |len| (len as usize).min(part))
            .max(64 * 1024);
        let _memory = self.shared.limits.reserve_memory(reserve).await;
        let mut writer = self
            .shared
            .staging
            .body_writer(&ctx.work.capture_id, &ctx.attempt_id);
        let idle = ctx.target.timeouts.idle();
        let streamed: Result<(), JobError> = async {
            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(self.deadline_error());
                }
                let frame = tokio::select! {
                    _ = ctx.cancel.cancelled() => return Err(JobError::Cancelled),
                    frame = tokio::time::timeout(idle.min(remaining), response.body.frame()) => frame,
                };
                let frame = match frame {
                    Err(_) => return Err(JobError::retry(backoff(ctx.policy, ctx.attempt), "body read stalled")),
                    Ok(None) => return Ok(()),
                    Ok(Some(Err(_))) => {
                        // Headers arrived but the body did not complete.
                        let failure = response.observation.lock().unwrap().failure.clone();
                        let mut error = match failure {
                            Some(failure) => self.classify(ctx, Some(failure)),
                            None => JobError::retry(backoff(ctx.policy, ctx.attempt), "response interrupted"),
                        };
                        if let JobError::Retry { exhausted, .. } = &mut error {
                            *exhausted = FailureCode::Truncated;
                        }
                        return Err(error);
                    }
                    Ok(Some(Ok(frame))) => frame,
                };
                let Ok(data) = frame.into_data() else { continue };
                if declared.is_some_and(|len| writer.size() + data.len() as u64 > len) {
                    return Err(JobError::Retry {
                        delay: backoff(ctx.policy, ctx.attempt),
                        reason: "body longer than Content-Length".into(),
                        exhausted: FailureCode::Truncated,
                        dependency: None,
                    });
                }
                if writer.size() + data.len() as u64 > max_bytes {
                    return Err(JobError::terminal(
                        FailureCode::ResponseTooLarge,
                        "response exceeds the capture policy byte limit",
                    ));
                }
                writer.write(&data).await.map_err(|_| JobError::Retry {
                    delay: Duration::from_secs(self.shared.loaded.config.limits.dependency_pause_seconds),
                    reason: "staging store rejected body part".into(),
                    exhausted: FailureCode::RetriesExhausted,
                    dependency: Some(Dependency::Storage),
                })?;
            }
        }
        .await;
        if let Err(error) = streamed {
            writer.abort().await;
            return Err(error);
        }

        if declared.is_some_and(|len| len != writer.size()) {
            writer.abort().await;
            return Err(JobError::Retry {
                delay: backoff(ctx.policy, ctx.attempt),
                reason: "body length differs from Content-Length".into(),
                exhausted: FailureCode::Truncated,
                dependency: None,
            });
        }
        let key = writer.key().to_owned();
        let staged = writer.finish().await.map_err(|_| JobError::Retry {
            delay: Duration::from_secs(self.shared.loaded.config.limits.dependency_pause_seconds),
            reason: "staging store did not commit body".into(),
            exhausted: FailureCode::RetriesExhausted,
            dependency: Some(Dependency::Storage),
        })?;

        let secrets = self.shared.loaded.secret_values();
        let (response_headers, redacted_headers) =
            policy::record_headers(&upstream_headers, &secrets);
        let remote_ip = response
            .observation
            .lock()
            .unwrap()
            .remote
            .map(|a| a.ip().to_string());
        let capture = CaptureRef {
            schema_version: CAPTURE_REF_SCHEMA_VERSION,
            capture_id: ctx.work.capture_id.clone(),
            fetch_key: ctx.work.fetch_key.clone(),
            job_id: ctx.work.job_id.clone(),
            attempt_id: ctx.attempt_id.clone(),
            namespace: ctx.work.namespace.clone(),
            target: job.target.clone(),
            method: job.method,
            user_agent_profile: job.user_agent_profile.clone(),
            capture_policy: job.capture_policy.clone(),
            template: job.instruction.clone(),
            requested_url: requested.to_url_string(),
            effective_url: final_url.to_url_string(),
            redirects,
            fetched_at: response.received_at,
            remote_ip,
            protocol: "HTTP/1.1".into(),
            status,
            content_type: content_type
                .filter(|_| !redacted_headers.contains(&"content-type".to_owned())),
            content_encoding: policy::header(&upstream_headers, "content-encoding")
                .map(vcapture::latin1_decode),
            response_headers,
            redacted_headers,
            body: staged,
            evidence_required: ctx.work.evidence_required,
        };
        if let Err(error) = capture.validate() {
            self.shared.staging.discard(&key).await;
            return Err(JobError::terminal(
                FailureCode::ResponseTooLarge,
                format!("response metadata rejected: {error}"),
            ));
        }
        match self.shared.staging.commit_manifest(&capture).await {
            Ok(ManifestCommit::Committed) => Ok(capture),
            Ok(ManifestCommit::AlreadyCommitted(existing)) => {
                // Another attempt won; ours is an orphan. One logical capture.
                self.shared.staging.discard(&key).await;
                Ok(*existing)
            }
            Err(_) => Err(JobError::Retry {
                delay: Duration::from_secs(
                    self.shared.loaded.config.limits.dependency_pause_seconds,
                ),
                reason: "staging store did not commit manifest".into(),
                exhausted: FailureCode::RetriesExhausted,
                dependency: Some(Dependency::Storage),
            }),
        }
    }
}

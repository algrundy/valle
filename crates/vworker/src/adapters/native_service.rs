//! The localhost HTTP call from Vworker to the Sact service beside it.
//!
//! ```text
//! NATS ──▶ Vworker ──▶ POST http://127.0.0.1:<port>/v1/invoke ──▶ Sact service
//!                       Authorization: Bearer <mounted token>
//!                       x-valle-principal-id / -space-id / -deployment-id
//! ```
//!
//! Three properties are structural rather than conventional.
//!
//! **The endpoint is loopback, and checked at startup.** The base URL is
//! validated once, when the client is built, so a mis-rendered pod spec fails
//! the worker rather than sending a credential to whatever host it named. The
//! path is a constant this module owns; the configured URL contributes only a
//! scheme, a host, and a port.
//!
//! **The token is read once.** It goes into a redacted, zeroizing container
//! and is turned into a header value at startup. Nothing on the request path
//! touches the filesystem, and nothing anywhere renders it.
//!
//! **Identity travels in headers, not in the body.** The invocation document a
//! service deserializes can never name its own principal, which is what keeps
//! the service's authenticator the only thing able to construct an
//! authoritative context.

use std::time::Duration;

use reqwest::{
    StatusCode,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue},
};
use valle_core::{
    context::{DataScope, ExecutionContext},
    jobs::Job,
    services::{
        NATIVE_SERVICE_INVOCATION_PATH, NATIVE_SERVICE_PROTOCOL_VERSION, NativeServiceFailure,
        NativeServiceInvocation, NativeServiceResult, VALLE_DEPLOYMENT_HEADER,
        VALLE_PRINCIPAL_HEADER, VALLE_SPACE_HEADER,
    },
};
use zeroize::Zeroizing;

use crate::WorkerError;

/// Where a service publishes its own identity, used by the startup handshake
/// below.
const NATIVE_SERVICE_INFO_PATH: &str = "/v1/info";

/// Deadline for one identity handshake attempt.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long to wait before the first retry, and the ceiling the wait grows to.
/// Short at first because the common case is losing the race by milliseconds.
const INITIAL_HANDSHAKE_BACKOFF: Duration = Duration::from_millis(100);
const MAXIMUM_HANDSHAKE_BACKOFF: Duration = Duration::from_secs(2);

/// How long a worker waits for the service beside it before giving up.
///
/// Comfortably shorter than the 60s startup probe Valled renders, so the
/// worker reports a useful reason before Kubernetes restarts the container
/// for taking too long to start.
pub const DEFAULT_HANDSHAKE_BUDGET: Duration = Duration::from_secs(30);

/// Why an identity handshake did not succeed.
///
/// The split is the whole point: one variant is worth waiting on and the
/// other never is.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    /// The service has not finished starting. Retrying is the right answer.
    #[error("{0}")]
    Unavailable(String),
    /// The service on the other end is not the one this pod was rendered
    /// with. Retrying cannot change that.
    #[error("{0}")]
    Mismatched(String),
}

/// Ceiling on a response body before it is deserialized.
///
/// A native service returns references, not payloads, so a legitimate result
/// is a few kilobytes. Capping before `serde` runs means a service that
/// malfunctions cannot exhaust the worker's memory from inside the pod.
const MAXIMUM_RESPONSE_BYTES: usize = 1024 * 1024;

/// The principal a job with no tenant acts as.
///
/// Public work is still *someone's* work as far as the service's audit trail
/// is concerned, and a blank principal would be indistinguishable from a bug
/// in the identity plumbing. These are fixed strings the service can
/// recognize, not a way to widen authority: a public job is authorized by its
/// binding exactly as a private one is.
pub const INTERNAL_PRINCIPAL_ID: &str = "valle:vworker";
pub const INTERNAL_SPACE_ID: &str = "valle:public";

/// The token presented on every invocation.
///
/// It is not a `String` anywhere it could be printed: the only shape it takes
/// after startup is a `HeaderValue` already marked sensitive.
struct MountedToken(HeaderValue);

impl std::fmt::Debug for MountedToken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("<redacted>")
    }
}

/// Calls the colocated native service over loopback HTTP.
#[derive(Debug)]
pub struct NativeServiceClient {
    http: reqwest::Client,
    invoke_url: reqwest::Url,
    info_url: reqwest::Url,
    deployment_id: String,
    token: MountedToken,
}

impl NativeServiceClient {
    /// Builds the client from the environment Valled renders into the pod.
    pub async fn from_environment(deployment_id: impl Into<String>) -> anyhow::Result<Self> {
        let base = required("VWORKER_NATIVE_SERVICE_URL")?;
        let token_file = required("VWORKER_NATIVE_SERVICE_AUTH_TOKEN_FILE")?;
        Self::connect(&base, &token_file, deployment_id).await
    }

    pub async fn connect(
        base: &str,
        token_file: &str,
        deployment_id: impl Into<String>,
    ) -> anyhow::Result<Self> {
        let deployment_id = deployment_id.into();
        anyhow::ensure!(
            !deployment_id.trim().is_empty(),
            "the native service client needs a deployment id"
        );
        let base = validate_base_url(base)?;
        // The path is ours, not the configuration's: a base URL contributes a
        // scheme, a host, and a port and nothing else.
        let invoke_url = base.join(NATIVE_SERVICE_INVOCATION_PATH)?;
        let info_url = base.join(NATIVE_SERVICE_INFO_PATH)?;

        let token = Zeroizing::new(tokio::fs::read(token_file).await.map_err(|error| {
            anyhow::anyhow!("native service auth token {token_file} could not be read: {error}")
        })?);
        let token = mounted_token(&token, token_file)?;

        // One client for the process: connection reuse to a loopback peer, and
        // one place the timeout and redirect policy are decided.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()?;

        Ok(Self {
            http,
            invoke_url,
            info_url,
            deployment_id,
            token,
        })
    }

    /// Waits for the service beside us to answer, then confirms it is the one
    /// this worker was deployed with.
    ///
    /// Both containers in the pod start at the same moment, and a startup
    /// probe delays neither of them — it only decides when the pod counts as
    /// started. So the very first handshake usually races the Sact process's
    /// listener, and a single attempt would turn an ordinary cold start into a
    /// crash loop: Vworker exits, Kubernetes restarts it, and it races the
    /// listener again.
    ///
    /// The distinction that makes retrying safe is between *not yet* and
    /// *not this service*. A refused connection, a timeout, or a 5xx means the
    /// service has not finished starting, and waiting is the right answer. A
    /// contradictory identity — a different service id, a different
    /// deployment, a 401, a body that is not a description — is a
    /// mis-rendered pod, and no amount of waiting will change it, so it fails
    /// on the spot.
    pub async fn await_identity(
        &self,
        expected_service_id: &str,
        budget: Duration,
    ) -> Result<(), IdentityError> {
        let deadline = tokio::time::Instant::now() + budget;
        let mut backoff = INITIAL_HANDSHAKE_BACKOFF;
        let mut attempts = 0_u32;

        loop {
            attempts += 1;
            let waiting = match self.verify_identity(expected_service_id).await {
                Ok(()) => {
                    if attempts > 1 {
                        tracing::info!(
                            attempts,
                            "the pod-local native service answered its identity handshake"
                        );
                    }
                    return Ok(());
                }
                Err(IdentityError::Mismatched(reason)) => {
                    return Err(IdentityError::Mismatched(reason));
                }
                Err(IdentityError::Unavailable(reason)) => reason,
            };

            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(IdentityError::Unavailable(format!(
                    "{waiting} (gave up after {attempts} attempts in {}s)",
                    budget.as_secs()
                )));
            }
            tracing::debug!(
                attempts,
                reason = %waiting,
                "waiting for the pod-local native service to start"
            );
            // Never sleep past the deadline: the surrounding startup probe is
            // the outer bound, and overshooting it would get this container
            // restarted while it was still waiting politely.
            tokio::time::sleep(backoff.min(deadline - now)).await;
            backoff = (backoff * 2).min(MAXIMUM_HANDSHAKE_BACKOFF);
        }
    }

    /// One identity handshake.
    ///
    /// A pod is a single failure domain, so this is not a security boundary —
    /// it turns a misconfiguration into a clear startup failure instead of a
    /// confusing 403 on the first real job.
    pub async fn verify_identity(&self, expected_service_id: &str) -> Result<(), IdentityError> {
        #[derive(serde::Deserialize)]
        struct ServiceDescription {
            service_id: String,
            deployment_id: String,
        }

        let response = self
            .http
            .get(self.info_url.clone())
            .headers(self.headers(INTERNAL_PRINCIPAL_ID, INTERNAL_SPACE_ID))
            .timeout(HANDSHAKE_TIMEOUT)
            .send()
            .await
            .map_err(|error| {
                // A refused connection or a timeout is the listener not being
                // up yet, which is the normal cold start.
                IdentityError::Unavailable(format!("the service is not answering yet: {error}"))
            })?;

        let status = response.status();
        if !status.is_success() {
            let reason = format!("the native service did not describe itself: HTTP {status}");
            // 5xx and 429 are a service that is starting, draining, or
            // saturated. Anything else — a 401, a 404 — says the thing on the
            // other end is not the service this pod was rendered with.
            return Err(if status.is_server_error() || status.as_u16() == 429 {
                IdentityError::Unavailable(reason)
            } else {
                IdentityError::Mismatched(reason)
            });
        }

        // The same bounded reader as an invocation: a service that is
        // malfunctioning badly enough to stream forever should not be able to
        // do it during the handshake either.
        let body = read_bounded(response)
            .await
            .map_err(|error| IdentityError::Mismatched(error.to_string()))?;
        let description: ServiceDescription = serde_json::from_slice(&body).map_err(|error| {
            IdentityError::Mismatched(format!("the service description is not valid: {error}"))
        })?;

        if description.service_id != expected_service_id {
            return Err(IdentityError::Mismatched(format!(
                "the pod-local service calls itself `{}`, not `{expected_service_id}`",
                description.service_id
            )));
        }
        if description.deployment_id != self.deployment_id {
            return Err(IdentityError::Mismatched(
                "the pod-local service belongs to another deployment".into(),
            ));
        }
        Ok(())
    }

    /// Invokes the service for one job.
    ///
    /// `timeout` is the binding's ceiling. It covers the whole exchange
    /// including the connection, so a service that accepts a connection and
    /// then stops reading cannot hold a worker slot open indefinitely.
    pub async fn invoke(
        &self,
        job: &Job,
        timeout: Duration,
    ) -> Result<NativeServiceResult, WorkerError> {
        let (principal_id, space_id) = identity(&job.execution);
        let invocation = invocation(job)?;

        let response = self
            .http
            .post(self.invoke_url.clone())
            .headers(self.headers(principal_id, space_id))
            .timeout(timeout)
            .json(&invocation)
            .send()
            .await
            .map_err(transport_failure)?;

        let status = response.status();
        let body = read_bounded(response).await?;
        if !status.is_success() {
            return Err(status_failure(status, &body));
        }

        let result: NativeServiceResult = serde_json::from_slice(&body).map_err(|error| {
            // A success status with a body the contract does not describe is
            // the service breaking its own contract. Retrying cannot fix it.
            WorkerError::Execution {
                message: format!("native service returned a malformed result: {error}"),
                retryable: false,
            }
        })?;
        result.validate().map_err(|error| WorkerError::Execution {
            message: format!("native service returned an invalid result: {error}"),
            retryable: false,
        })?;
        Ok(result)
    }

    /// The four headers every invocation carries.
    fn headers(&self, principal_id: &str, space_id: &str) -> HeaderMap {
        let mut headers = HeaderMap::with_capacity(5);
        headers.insert(AUTHORIZATION, self.token.0.clone());
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        for (name, value) in [
            (VALLE_PRINCIPAL_HEADER, principal_id),
            (VALLE_SPACE_HEADER, space_id),
            (VALLE_DEPLOYMENT_HEADER, self.deployment_id.as_str()),
        ] {
            // Every value here has already passed `validate_token` (job
            // validation) or is a constant, so a rejected header value means a
            // bug rather than hostile input; dropping it would produce a
            // confusing 401, so the header is simply omitted and the service's
            // own missing-identity check fails the request honestly.
            if let Ok(value) = HeaderValue::from_str(value) {
                headers.insert(HeaderName::from_static(name), value);
            }
        }
        headers
    }
}

/// Builds the invocation document for one service-lane job.
///
/// The transform reference is forwarded exactly as Valled pinned it. A job
/// without a native-service target never reaches the wire: it is a component
/// job routed to the wrong lane, and no retry can change that.
fn invocation(job: &Job) -> Result<NativeServiceInvocation, WorkerError> {
    let target = job
        .native_service_target()
        .map_err(|error| WorkerError::Invalid(error.to_string()))?;
    let invocation = NativeServiceInvocation {
        schema_version: NATIVE_SERVICE_PROTOCOL_VERSION,
        job_id: job.id.clone(),
        idempotency_key: job.idempotency_key.clone(),
        execution: job.execution.clone(),
        binding_id: job.binding_id.clone(),
        inputs: job.inputs.clone(),
        transform: target.transform.clone(),
    };
    invocation
        .validate()
        .map_err(|error| WorkerError::Invalid(error.to_string()))?;
    Ok(invocation)
}

/// Collects a response body, abandoning it the moment it would cross the cap.
///
/// A declared `Content-Length` is checked first, because rejecting on the
/// header costs nothing. It is only a hint, though: a chunked response
/// declares no length at all, so the limit has to hold while the body is being
/// read rather than after. `bytes()` would buffer the whole thing first, which
/// means a service that streamed forever could exhaust the worker's memory
/// while the check that was supposed to stop it waited for the stream to end.
async fn read_bounded(response: reqwest::Response) -> Result<Vec<u8>, WorkerError> {
    use futures_util::StreamExt as _;

    let too_large = || WorkerError::Execution {
        message: "native service response exceeds the worker's size limit".into(),
        retryable: false,
    };

    if response
        .content_length()
        .is_some_and(|length| length > MAXIMUM_RESPONSE_BYTES as u64)
    {
        return Err(too_large());
    }

    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(transport_failure)?;
        if body.len() + chunk.len() > MAXIMUM_RESPONSE_BYTES {
            // Dropping the stream here closes the connection, so a service
            // that will not stop sending is disconnected rather than drained.
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// Derives the identity a job acts under.
///
/// A private job carries its tenant; a public one uses the fixed internal
/// identity. The worker never invents a tenant, and it never lets a job body
/// choose one.
fn identity(execution: &ExecutionContext) -> (&str, &str) {
    match &execution.scope {
        DataScope::Private { tenant } => (tenant.tenant_id().as_str(), tenant.cell_id()),
        DataScope::Public => (INTERNAL_PRINCIPAL_ID, INTERNAL_SPACE_ID),
    }
}

/// Maps an HTTP status onto a retry disposition.
///
/// The service's own `retryable` flag may only *narrow* this. A service can
/// decline to be retried; it cannot talk a worker into retrying a 403.
fn status_failure(status: StatusCode, body: &[u8]) -> WorkerError {
    let failure: Option<NativeServiceFailure> = serde_json::from_slice(body).ok();
    let detail = failure
        .as_ref()
        .map(NativeServiceFailure::to_string)
        .unwrap_or_else(|| format!("HTTP {status}"));

    match status.as_u16() {
        // Terminal: nothing about a retry changes the answer. 401 and 403 in
        // particular are a wiring or authorization fault, and hammering them
        // only produces a louder audit trail of the same denial.
        400 | 401 | 403 | 404 | 409 | 501 | 413 => WorkerError::Execution {
            message: format!("native service refused the job: {detail}"),
            retryable: false,
        },
        // Retryable: the service is draining, saturated, or its backend is
        // briefly away.
        429 | 502 | 503 | 504 => WorkerError::Execution {
            message: format!("native service is temporarily unavailable: {detail}"),
            retryable: failure.as_ref().is_none_or(|failure| failure.retryable),
        },
        _ => WorkerError::Execution {
            message: format!("native service failed: {detail}"),
            retryable: false,
        },
    }
}

/// Maps a transport-level failure onto a retry disposition.
///
/// A refused connection, a reset, or a timeout all mean the same thing here:
/// the service beside us was not able to answer this time. The pod's
/// readiness gate already keeps a worker out of rotation while its service is
/// starting, so these are transient by construction.
fn transport_failure(error: reqwest::Error) -> WorkerError {
    let retryable = error.is_timeout() || error.is_connect() || error.is_request();
    WorkerError::Execution {
        message: format!("native service call failed: {error}"),
        retryable,
    }
}

/// Validates the configured base URL and strips it back to an origin.
fn validate_base_url(value: &str) -> anyhow::Result<reqwest::Url> {
    let mut url = reqwest::Url::parse(value)
        .map_err(|error| anyhow::anyhow!("native service URL is not a URL: {error}"))?;
    anyhow::ensure!(
        url.scheme() == "http",
        "the native service endpoint must use pod-local HTTP"
    );
    let loopback = url.host_str().is_some_and(|host| {
        // A URL renders an IPv6 host bracketed; `IpAddr` does not parse those.
        let host = host.trim_start_matches('[').trim_end_matches(']');
        host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    });
    anyhow::ensure!(
        loopback,
        "the native service endpoint must be loopback-only"
    );
    anyhow::ensure!(
        url.username().is_empty() && url.password().is_none(),
        "the native service endpoint cannot carry credentials"
    );
    anyhow::ensure!(
        url.query().is_none() && url.fragment().is_none(),
        "the native service endpoint cannot carry a query or a fragment"
    );
    anyhow::ensure!(
        matches!(url.path(), "" | "/"),
        "the native service endpoint is an origin, not a path"
    );
    url.set_path("/");
    Ok(url)
}

/// Turns the mounted token file into the one header value it will ever be.
///
/// The same grammar the Sact runtime enforces on its side, checked here too:
/// a worker that presented a malformed token would fail every job with a 401
/// and no explanation of why.
fn mounted_token(bytes: &[u8], path: &str) -> anyhow::Result<MountedToken> {
    // One trailing newline is tolerated, because a secret written with `echo`
    // or an editor has one and the projection keeps it.
    let token = match bytes {
        [body @ .., b'\n'] => body,
        body => body,
    };
    anyhow::ensure!(
        !token.is_empty(),
        "native service auth token {path} is empty"
    );
    anyhow::ensure!(
        (16..=4096).contains(&token.len()),
        "native service auth token {path} is not a plausible token"
    );
    anyhow::ensure!(
        token.iter().all(|byte| (0x21..=0x7e).contains(byte)),
        "native service auth token {path} contains an unsupported character"
    );

    let mut header = Zeroizing::new(Vec::with_capacity(7 + token.len()));
    header.extend_from_slice(b"Bearer ");
    header.extend_from_slice(token);
    let mut value = HeaderValue::from_bytes(&header)
        .map_err(|_| anyhow::anyhow!("native service auth token {path} is not a header value"))?;
    // Keeps the token out of `Debug` renderings of the header map.
    value.set_sensitive(true);
    Ok(MountedToken(value))
}

fn required(name: &str) -> anyhow::Result<String> {
    let value = std::env::var(name).map_err(|_| anyhow::anyhow!("{name} is required"))?;
    anyhow::ensure!(!value.trim().is_empty(), "{name} cannot be empty");
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use valle_core::context::{TenantContext, TenantId};

    #[test]
    fn only_a_loopback_http_origin_is_accepted() {
        validate_base_url("http://127.0.0.1:8080").unwrap();
        validate_base_url("http://localhost:8080").unwrap();
        validate_base_url("http://[::1]:8080").unwrap();

        for hostile in [
            // Another host entirely: the token must never leave the pod.
            "http://vreader.valle.svc.cluster.local:8080",
            "http://10.0.0.5:8080",
            // TLS to loopback is not a thing this pod terminates.
            "https://127.0.0.1:8080",
            // Anything that could smuggle a second destination or a secret.
            "http://user:password@127.0.0.1:8080",
            "http://127.0.0.1:8080?token=x",
            "http://127.0.0.1:8080#fragment",
            "http://127.0.0.1:8080/some/prefix",
            "not-a-url",
        ] {
            assert!(validate_base_url(hostile).is_err(), "accepted {hostile}");
        }
    }

    #[test]
    fn the_invocation_path_comes_from_the_worker_not_the_configuration() {
        let base = validate_base_url("http://127.0.0.1:8080").unwrap();
        assert_eq!(
            base.join(NATIVE_SERVICE_INVOCATION_PATH).unwrap().as_str(),
            "http://127.0.0.1:8080/v1/invoke"
        );
    }

    #[test]
    fn a_token_is_validated_and_never_renderable() {
        let token = b"0123456789abcdef0123456789abcdef";
        let mounted = mounted_token(token, "/run/valle/service-runtime/auth-token").unwrap();
        assert_eq!(format!("{mounted:?}"), "<redacted>");
        assert!(mounted.0.is_sensitive());

        for hostile in [&b""[..], b"\n", b"short", b"has space in it 0123456789"] {
            assert!(
                mounted_token(hostile, "/path").is_err(),
                "accepted {hostile:?}"
            );
        }
        // One trailing newline is what a projected secret looks like.
        mounted_token(b"0123456789abcdef0123456789abcdef\n", "/path").unwrap();
    }

    #[test]
    fn a_private_job_acts_as_its_tenant_and_a_public_one_as_the_worker() {
        let public = ExecutionContext::public("execution-1", "trace-1");
        assert_eq!(
            identity(&public),
            (INTERNAL_PRINCIPAL_ID, INTERNAL_SPACE_ID)
        );

        let tenant = Arc::new(
            TenantContext::authenticated(TenantId::authenticated("tenant-a").unwrap(), "cell-1", 1)
                .unwrap(),
        );
        let private = ExecutionContext::private("execution-1", "trace-1", tenant);
        assert_eq!(identity(&private), ("tenant-a", "cell-1"));
    }

    #[test]
    fn the_status_table_matches_the_documented_retry_dispositions() {
        let terminal = [400, 401, 403, 404, 409, 413, 501];
        let retryable = [429, 502, 503, 504];

        for status in terminal {
            let error = status_failure(StatusCode::from_u16(status).unwrap(), b"");
            assert!(!error.retryable(), "{status} must be terminal");
        }
        for status in retryable {
            let error = status_failure(StatusCode::from_u16(status).unwrap(), b"");
            assert!(error.retryable(), "{status} must be retryable");
        }
        // An unrecognized status is terminal: a worker should not invent a
        // retry policy for an answer it does not understand.
        assert!(!status_failure(StatusCode::from_u16(418).unwrap(), b"").retryable());
    }

    #[test]
    fn a_service_may_decline_a_retry_but_cannot_demand_one() {
        let declined = br#"{"code":"invalid_request","message":"no","retryable":false}"#;
        assert!(!status_failure(StatusCode::SERVICE_UNAVAILABLE, declined).retryable());

        // A 403 that claims to be retryable is still terminal.
        let demanded = br#"{"code":"forbidden","message":"no","retryable":true}"#;
        assert!(!status_failure(StatusCode::FORBIDDEN, demanded).retryable());
    }

    #[test]
    fn a_service_failure_body_reaches_the_operator_intact() {
        let body = br#"{"request_id":"018f-1","code":"backend_unavailable","message":"the configured storage backend is temporarily unavailable","retryable":true}"#;
        let error = status_failure(StatusCode::SERVICE_UNAVAILABLE, body).to_string();
        assert!(error.contains("backend_unavailable"), "{error}");
        assert!(error.contains("018f-1"), "{error}");
    }
}

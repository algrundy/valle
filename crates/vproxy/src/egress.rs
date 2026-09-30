//! The Pingora HTTP proxy service: the only code path that opens upstream
//! connections.
//!
//! It listens solely on a private Unix socket and is not a forward proxy. A
//! downstream request selects nothing: it presents a single-use ticket that the
//! in-process worker issued for a fully validated [`HopPlan`] (destination IP,
//! SNI host, method, path, headers, limits). Without a live ticket the request
//! is refused before any upstream is chosen. The upstream request is rebuilt
//! from the plan, so no downstream header (including the ticket) ever leaves.
//!
//! Pingora phases used, in order (see Pingora's user guide, phase.md):
//! `request_filter` (ticket) → `upstream_peer` (pinned IP, TLS verify, timeouts)
//! → `connected_to_upstream` (record IP/reuse) → `upstream_request_filter`
//! (rebuild request) → `upstream_response_filter` (record head, size check) →
//! `upstream_response_body_filter` (byte ceiling) → `fail_to_proxy` (classify).
use crate::{config::Scheme, config::Timeouts, policy::HopUrl};
use async_trait::async_trait;
use bytes::Bytes;
use pingora::{
    Error, ErrorType, Result,
    http::{RequestHeader, ResponseHeader},
    protocols::Digest,
    proxy::{FailToProxy, ProxyHttp, Session},
    upstreams::peer::{ALPN, HttpPeer, Peer},
};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use vcapture::page::PageMethod;

pub const TICKET_HEADER: &str = "x-vproxy-ticket";
/// Pooled upstream connections idle longer than this are closed.
const POOL_IDLE: Duration = Duration::from_secs(60);

/// Everything Pingora needs for one upstream exchange, decided by the worker.
pub struct HopPlan {
    pub url: HopUrl,
    pub method: PageMethod,
    /// Resolved and policy-checked; Pingora connects to exactly this address.
    pub destination: SocketAddr,
    /// Profile headers and, for the target's own host only, the credential.
    pub headers: Vec<(http::HeaderName, http::HeaderValue)>,
    pub timeouts: Timeouts,
    pub max_bytes: u64,
    pub ca: Option<Arc<Box<[pingora::tls::x509::X509]>>>,
    pub observation: Arc<Mutex<HopObservation>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EgressFailure {
    TooLarge,
    ConnectTimeout,
    Connect,
    TlsHandshake,
    CertificateInvalid,
    ReadTimeout,
    Upstream(String),
}

/// What Pingora saw upstream, shared back to the worker.
#[derive(Debug, Default)]
pub struct HopObservation {
    pub status: Option<u16>,
    /// Upstream response headers as received (names lowercase).
    pub headers: Vec<(String, Vec<u8>)>,
    pub remote: Option<SocketAddr>,
    pub reused_connection: bool,
    pub body_bytes: u64,
    pub upstream_complete: bool,
    pub failure: Option<EgressFailure>,
}

/// Single-use tickets. Unknown, reused or expired tickets are refused.
#[derive(Default)]
pub struct Tickets(Mutex<HashMap<String, HopPlan>>);

impl Tickets {
    pub fn issue(&self, plan: HopPlan) -> String {
        let ticket = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        self.0.lock().unwrap().insert(ticket.clone(), plan);
        ticket
    }

    fn take(&self, ticket: &str) -> Option<HopPlan> {
        self.0.lock().unwrap().remove(ticket)
    }

    /// Drops a ticket the worker could not deliver (e.g. socket closed).
    pub fn revoke(&self, ticket: &str) {
        self.take(ticket);
    }

    pub fn outstanding(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

pub struct EgressProxy {
    pub tickets: Arc<Tickets>,
}

fn observe(ctx: &Option<HopPlan>, f: impl FnOnce(&mut HopObservation)) {
    if let Some(plan) = ctx {
        f(&mut plan.observation.lock().unwrap());
    }
}

#[async_trait]
impl ProxyHttp for EgressProxy {
    type CTX = Option<HopPlan>;

    fn new_ctx(&self) -> Self::CTX {
        None
    }

    async fn request_filter(&self, session: &mut Session, ctx: &mut Self::CTX) -> Result<bool> {
        let plan = session
            .req_header()
            .headers
            .get(TICKET_HEADER)
            .and_then(|value| value.to_str().ok())
            .and_then(|ticket| self.tickets.take(ticket));
        match plan {
            Some(plan) => {
                *ctx = Some(plan);
                Ok(false)
            }
            None => {
                // Not an open proxy: no ticket, no upstream.
                session.respond_error(403).await?;
                Ok(true)
            }
        }
    }

    async fn upstream_peer(
        &self,
        _session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> Result<Box<HttpPeer>> {
        let plan = ctx
            .as_ref()
            .ok_or_else(|| Error::explain(ErrorType::InternalError, "missing hop plan"))?;
        let tls = plan.url.scheme == Scheme::Https;
        // SNI is always the configured host name: an empty SNI would disable
        // certificate verification in Pingora's OpenSSL connector.
        let mut peer = HttpPeer::new(plan.destination, tls, plan.url.host.clone());
        let options = &mut peer.options;
        options.verify_cert = true;
        options.verify_hostname = true;
        options.alternative_cn = None;
        options.connection_timeout = Some(plan.timeouts.connect());
        options.total_connection_timeout = Some(plan.timeouts.tls());
        // Backstop for header and body reads; the worker enforces the finer
        // header budget and per-frame idle timeout itself.
        options.read_timeout = Some(plan.timeouts.idle().max(plan.timeouts.header()));
        options.write_timeout = Some(plan.timeouts.idle());
        options.idle_timeout = Some(POOL_IDLE);
        options.alpn = ALPN::H1;
        options.ca = plan.ca.clone();
        Ok(Box::new(peer))
    }

    async fn connected_to_upstream(
        &self,
        _session: &mut Session,
        reused: bool,
        peer: &HttpPeer,
        _fd: std::os::unix::io::RawFd,
        _digest: Option<&Digest>,
        ctx: &mut Self::CTX,
    ) -> Result<()> {
        let remote = peer.address().as_inet().copied();
        observe(ctx, |o| {
            o.reused_connection = reused;
            o.remote = remote;
        });
        Ok(())
    }

    async fn upstream_request_filter(
        &self,
        _session: &mut Session,
        upstream_request: &mut RequestHeader,
        ctx: &mut Self::CTX,
    ) -> Result<()> {
        let plan = ctx
            .as_ref()
            .ok_or_else(|| Error::explain(ErrorType::InternalError, "missing hop plan"))?;
        // Rebuilt from scratch: nothing from the downstream request survives.
        let mut request = RequestHeader::build(
            plan.method.as_str(),
            plan.url.path_and_query.as_bytes(),
            Some(plan.headers.len() + 1),
        )?;
        request.insert_header(http::header::HOST, plan.url.authority())?;
        for (name, value) in &plan.headers {
            request.append_header(name.clone(), value.clone())?;
        }
        *upstream_request = request;
        Ok(())
    }

    async fn upstream_response_filter(
        &self,
        _session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut Self::CTX,
    ) -> Result<()> {
        let Some(plan) = ctx.as_ref() else {
            return Ok(());
        };
        if upstream_response.status.is_informational() {
            return Ok(());
        }
        let headers: Vec<(String, Vec<u8>)> = upstream_response
            .headers
            .iter()
            .map(|(name, value)| (name.as_str().to_owned(), value.as_bytes().to_vec()))
            .collect();
        let declared = upstream_response
            .headers
            .get(http::header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let mut observation = plan.observation.lock().unwrap();
        observation.status = Some(upstream_response.status.as_u16());
        observation.headers = headers;
        if plan.method == PageMethod::Get && declared.is_some_and(|len| len > plan.max_bytes) {
            observation.failure = Some(EgressFailure::TooLarge);
            return Error::e_explain(
                ErrorType::Custom("response too large"),
                "declared Content-Length over limit",
            );
        }
        Ok(())
    }

    fn upstream_response_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<Bytes>,
        end_of_stream: bool,
        ctx: &mut Self::CTX,
    ) -> Result<Option<Duration>> {
        let Some(plan) = ctx.as_ref() else {
            return Ok(None);
        };
        let mut observation = plan.observation.lock().unwrap();
        if let Some(chunk) = body {
            observation.body_bytes += chunk.len() as u64;
            if observation.body_bytes > plan.max_bytes {
                observation.failure = Some(EgressFailure::TooLarge);
                return Error::e_explain(
                    ErrorType::Custom("response too large"),
                    "body over limit",
                );
            }
        }
        if end_of_stream {
            observation.upstream_complete = true;
        }
        Ok(None)
    }

    async fn fail_to_proxy(
        &self,
        session: &mut Session,
        e: &Error,
        ctx: &mut Self::CTX,
    ) -> FailToProxy {
        let failure = match e.etype() {
            ErrorType::ConnectTimedout | ErrorType::TLSHandshakeTimedout => {
                Some(EgressFailure::ConnectTimeout)
            }
            ErrorType::ConnectRefused | ErrorType::ConnectNoRoute | ErrorType::ConnectError => {
                Some(EgressFailure::Connect)
            }
            ErrorType::InvalidCert => Some(EgressFailure::CertificateInvalid),
            ErrorType::TLSHandshakeFailure | ErrorType::HandshakeError => {
                Some(EgressFailure::TlsHandshake)
            }
            ErrorType::ReadTimedout | ErrorType::WriteTimedout => Some(EgressFailure::ReadTimeout),
            _ if matches!(e.esource(), pingora::ErrorSource::Upstream) => {
                Some(EgressFailure::Upstream(e.etype().as_str().to_owned()))
            }
            _ => None,
        };
        observe(ctx, |o| {
            if o.failure.is_none() {
                o.failure = failure;
            }
        });
        let code = match e.esource() {
            pingora::ErrorSource::Downstream => 0,
            _ => 502,
        };
        if code > 0 {
            let _ = session.respond_error(code).await;
        }
        FailToProxy {
            error_code: code,
            can_reuse_downstream: false,
        }
    }

    /// Error logs identify the hop without paths, queries or headers.
    fn request_summary(&self, _session: &Session, ctx: &Self::CTX) -> String {
        match ctx {
            Some(plan) => format!("vproxy hop {} {}", plan.method.as_str(), plan.url.host),
            None => "vproxy hop (no ticket)".into(),
        }
    }
}

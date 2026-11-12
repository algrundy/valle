//! Operator configuration. The only source of origins, credentials, header
//! profiles, limits and instruction templates; jobs merely select names.
use anyhow::{Context, Result, bail, ensure};
use ipnet::IpNet;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    net::IpAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use vcapture::{
    instructions::{InstructionSet, InstructionSetDocument, TemplateRef},
    page::PageMethod,
};

pub const CONFIG_SCHEMA_VERSION: u32 = 1;
const S3_MIN_PART: usize = 5 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub schema_version: u32,
    /// Must equal the admitting vdupe page authority's namespace.
    pub namespace: String,
    pub nats: NatsConfig,
    pub staging: StagingConfig,
    pub listen: ListenConfig,
    pub limits: GlobalLimits,
    pub targets: BTreeMap<String, TargetConfig>,
    pub user_agent_profiles: BTreeMap<String, UserAgentProfile>,
    pub capture_policies: BTreeMap<String, CapturePolicy>,
    #[serde(default)]
    pub credentials: BTreeMap<String, CredentialConfig>,
    pub templates: Vec<InstructionSetDocument>,
    /// Unlocks per-target `test_*`/`allow_private_cidrs`/plaintext settings.
    /// Never enable outside local tests.
    #[serde(default)]
    pub dangerous_local_test_mode: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NatsConfig {
    pub url: String,
    #[serde(default)]
    pub token_file: Option<PathBuf>,
    #[serde(default)]
    pub credentials_file: Option<PathBuf>,
    #[serde(default)]
    pub allow_insecure_local: bool,
    pub work_subject: String,
    pub capture_subject: String,
    pub failure_subject: String,
    pub consumer_name: String,
    /// Redelivery timeout for an un-ACKed job. Progress ACKs extend it while a
    /// capture streams, so this bounds a *stalled* worker, not a slow fetch.
    #[serde(default = "default_ack_wait")]
    pub ack_wait_seconds: u64,
    /// Upper bound on delivered-but-unfinished jobs (the local queue depth).
    pub max_ack_pending: i64,
}

fn default_ack_wait() -> u64 {
    60
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StagingConfig {
    /// `file:///absolute/dir` or `s3://bucket` (endpoint/credentials from
    /// MINIO_ENDPOINT, MINIO_ACCESS_KEY, MINIO_SECRET_KEY, MINIO_REGION,
    /// MINIO_ALLOW_HTTP, matching vnet and vworker).
    pub url: String,
    #[serde(default)]
    pub prefix: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListenConfig {
    /// Private Unix socket for the in-process worker → Pingora hop (mode 0600).
    pub uds_path: PathBuf,
    /// Loopback address for `/readyz` and `/metrics`.
    #[serde(default)]
    pub readiness_addr: Option<String>,
    /// Authenticated CONNECT listener for Sact runners, scoped to one target.
    #[serde(default)]
    pub runner_egress: Option<RunnerEgressConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerEgressConfig {
    /// TCP address runners reach (the only egress their network policy allows).
    pub listen_addr: String,
    /// File (mode 0600) holding the runner's proxy token.
    pub token_file: PathBuf,
    /// The one target alias whose host, redirect hosts and port may be tunnelled.
    pub target: String,
    /// Listener certificate and key (PEM). Required unless
    /// `dangerous_local_test_mode` allows a plaintext listener.
    #[serde(default)]
    pub tls: Option<RunnerEgressTls>,
    /// Vnet's evidence store and capture-ID index prefix for archived reads.
    #[serde(default)]
    pub archive_index: Option<StagingConfig>,
    /// Recorded on runner captures; the policy also bounds what is accepted.
    pub capture_policy: String,
    pub user_agent_profile: String,
    pub template: TemplateRef,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunnerEgressTls {
    pub cert_file: PathBuf,
    pub key_file: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GlobalLimits {
    pub max_in_flight: usize,
    /// Total bytes the worker may hold for response buffering at once.
    pub memory_budget_bytes: usize,
    /// Per-capture buffer; also the multipart part size (>= 5 MiB for S3).
    pub buffer_bytes_per_capture: usize,
    /// Graceful-shutdown drain window for in-flight captures.
    pub drain_seconds: u64,
    /// After an object-store or broker failure, stop pulling new work this long.
    pub dependency_pause_seconds: u64,
    pub pingora_threads: usize,
    pub upstream_keepalive_pool_size: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scheme {
    Https,
    Http,
}

impl Scheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Https => "https",
            Self::Http => "http",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetConfig {
    pub scheme: Scheme,
    /// DNS name (IP literals are refused: TLS hostname verification needs a name).
    pub host: String,
    pub port: u16,
    /// Extra hosts a redirect may reach (same scheme and port). Credentials are
    /// never sent to them.
    #[serde(default)]
    pub redirect_hosts: Vec<String>,
    pub allowed_path_prefixes: Vec<String>,
    pub allowed_methods: Vec<PageMethod>,
    pub max_redirects: u8,
    #[serde(default)]
    pub credential: Option<String>,
    /// Concurrent requests to this target (its origin and redirect hosts).
    pub max_concurrency: usize,
    pub rate_limit: RateLimit,
    pub timeouts: Timeouts,
    #[serde(default)]
    pub allow_private_cidrs: Vec<IpNet>,
    #[serde(default)]
    pub test_resolve: BTreeMap<String, IpAddr>,
    #[serde(default)]
    pub test_ca_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimit {
    pub requests_per_second: f64,
    pub burst: u32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timeouts {
    pub dns_ms: u64,
    pub connect_ms: u64,
    /// TCP + TLS handshake.
    pub tls_ms: u64,
    /// Request sent → response header received.
    pub header_ms: u64,
    /// Longest gap between two body reads.
    pub idle_ms: u64,
    /// Whole job, including redirects and staging.
    pub total_ms: u64,
}

impl Timeouts {
    pub fn dns(&self) -> Duration {
        Duration::from_millis(self.dns_ms)
    }
    pub fn connect(&self) -> Duration {
        Duration::from_millis(self.connect_ms)
    }
    pub fn tls(&self) -> Duration {
        Duration::from_millis(self.tls_ms)
    }
    pub fn header(&self) -> Duration {
        Duration::from_millis(self.header_ms)
    }
    pub fn idle(&self) -> Duration {
        Duration::from_millis(self.idle_ms)
    }
    pub fn total(&self) -> Duration {
        Duration::from_millis(self.total_ms)
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserAgentProfile {
    pub user_agent: String,
    #[serde(default)]
    pub accept: Option<String>,
    #[serde(default)]
    pub accept_language: Option<String>,
    /// Content codings to request. The captured bytes keep this coding.
    #[serde(default)]
    pub accept_encoding: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapturePolicy {
    pub max_response_bytes: u64,
    /// e.g. `["200-299", "404", "410"]`.
    pub capture_statuses: Vec<String>,
    /// Media types (`text/html`) or type wildcards (`text/*`). Checked for
    /// responses with a body; HEAD and bodiless statuses skip it.
    pub content_types: Vec<String>,
    pub follow_redirects: bool,
    /// Deliveries (including the first) before a retryable failure is terminal.
    pub max_attempts: u32,
    pub retry_after_cap_seconds: u64,
    pub backoff_base_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialConfig {
    /// Header carrying the credential, e.g. `authorization` or `x-api-key`.
    pub header: String,
    /// Optional literal prefix such as `Bearer `.
    #[serde(default)]
    pub prefix: String,
    /// File holding the secret (mode 0600). Never inlined in config.
    pub value_file: PathBuf,
}

/// Credential material. Debug/Display never print the value.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

#[derive(Debug, Clone)]
pub struct LoadedCredential {
    pub header: http::HeaderName,
    /// Full header value (prefix + secret).
    pub value: Secret,
    /// The secret alone, for redaction scans: it matches whether an upstream
    /// echoes the whole header value or just the token.
    pub raw: Secret,
}

impl LoadedCredential {
    pub fn header_value(&self) -> Result<http::HeaderValue> {
        let mut value = http::HeaderValue::from_str(self.value.expose())
            .context("credential is not a valid header value")?;
        value.set_sensitive(true);
        Ok(value)
    }
}

/// Validated config plus loaded credentials, CA bundles and instruction sets.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub config: Config,
    pub credentials: BTreeMap<String, LoadedCredential>,
    pub templates: BTreeMap<TemplateRef, InstructionSet>,
    pub test_cas: BTreeMap<String, std::sync::Arc<Box<[pingora::tls::x509::X509]>>>,
    pub nats_token: Option<Secret>,
}

impl Loaded {
    /// Every secret value, for redaction scans of recorded metadata.
    pub fn secret_values(&self) -> Vec<&str> {
        let mut values: Vec<&str> = self.credentials.values().map(|c| c.raw.expose()).collect();
        if let Some(token) = &self.nats_token {
            values.push(token.expose());
        }
        values
    }
}

pub fn load(path: &Path) -> Result<Loaded> {
    let bytes = std::fs::read(path).context("read vproxy config")?;
    let config: Config = serde_json::from_slice(&bytes).context("parse vproxy config")?;
    Loaded::from_config(config)
}

pub(crate) fn read_private(path: &Path, label: &str) -> Result<String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .with_context(|| format!("{label} file"))?
        .permissions()
        .mode();
    ensure!(
        mode & 0o077 == 0,
        "{label} file must not be group/world accessible"
    );
    let value = std::fs::read_to_string(path).with_context(|| format!("read {label} file"))?;
    let value = value.trim().to_owned();
    ensure!(!value.is_empty(), "{label} file is empty");
    Ok(value)
}

fn header_safe(label: &str, value: &str) -> Result<()> {
    ensure!(
        !value.is_empty()
            && value.len() <= 1024
            && value.bytes().all(|b| b == b' ' || b.is_ascii_graphic()),
        "{label} must be printable ASCII"
    );
    Ok(())
}

impl Loaded {
    pub fn from_config(config: Config) -> Result<Self> {
        ensure!(
            config.schema_version == CONFIG_SCHEMA_VERSION,
            "unsupported vproxy config schema"
        );
        vcapture::validate_token("namespace", &config.namespace, 128)?;
        let nats = &config.nats;
        vcapture::validate_token("consumer name", &nats.consumer_name, 64)?;
        ensure!(
            !nats.consumer_name.contains('.'),
            "consumer name cannot contain dots"
        );
        for subject in [
            &nats.work_subject,
            &nats.capture_subject,
            &nats.failure_subject,
        ] {
            validate_subject(subject)?;
        }
        ensure!(
            nats.work_subject != nats.capture_subject
                && nats.capture_subject != nats.failure_subject,
            "subjects must be distinct"
        );
        ensure!(
            (5..=3600).contains(&nats.ack_wait_seconds),
            "ack_wait_seconds must be 5..=3600"
        );
        ensure!(
            (1..=100_000).contains(&nats.max_ack_pending),
            "max_ack_pending must be 1..=100000"
        );
        ensure!(
            nats.token_file.is_none() || nats.credentials_file.is_none(),
            "choose a NATS token file OR credentials file"
        );
        let nats_token = nats
            .token_file
            .as_deref()
            .map(|p| read_private(p, "NATS token").map(Secret))
            .transpose()?;

        let limits = &config.limits;
        ensure!(limits.max_in_flight >= 1, "max_in_flight must be positive");
        ensure!(
            limits.buffer_bytes_per_capture >= 64 * 1024,
            "buffer_bytes_per_capture must be >= 64 KiB"
        );
        if config.staging.url.starts_with("s3://") {
            ensure!(
                limits.buffer_bytes_per_capture >= S3_MIN_PART,
                "S3 staging needs buffer_bytes_per_capture >= 5 MiB (multipart part floor)"
            );
        } else {
            ensure!(
                config.staging.url.starts_with("file:///"),
                "staging url must be file:/// or s3://"
            );
        }
        ensure!(
            limits.memory_budget_bytes >= limits.buffer_bytes_per_capture,
            "memory_budget_bytes must hold at least one capture buffer"
        );
        ensure!(
            limits.pingora_threads >= 1,
            "pingora_threads must be positive"
        );
        ensure!(
            (1..=3600).contains(&limits.drain_seconds),
            "drain_seconds must be 1..=3600"
        );
        ensure!(
            limits.dependency_pause_seconds >= 1,
            "dependency_pause_seconds must be positive"
        );

        for (name, profile) in &config.user_agent_profiles {
            vcapture::validate_token("user-agent profile", name, 64)?;
            header_safe("user_agent", &profile.user_agent)?;
            for value in [
                &profile.accept,
                &profile.accept_language,
                &profile.accept_encoding,
            ]
            .into_iter()
            .flatten()
            {
                header_safe("profile header", value)?;
            }
        }
        for (name, policy) in &config.capture_policies {
            vcapture::validate_token("capture policy", name, 64)?;
            ensure!(
                policy.max_response_bytes >= 1 && policy.max_response_bytes <= 1 << 30,
                "policy {name}: max_response_bytes must be 1..=1 GiB"
            );
            ensure!(
                !policy.capture_statuses.is_empty(),
                "policy {name}: capture_statuses required"
            );
            for range in &policy.capture_statuses {
                parse_status_range(range)?;
            }
            ensure!(
                !policy.content_types.is_empty(),
                "policy {name}: content_types required"
            );
            for media in &policy.content_types {
                ensure!(
                    media.contains('/')
                        && media
                            .bytes()
                            .all(|b| b.is_ascii_graphic() && !b.is_ascii_uppercase()),
                    "policy {name}: content type must be lowercase type/subtype"
                );
            }
            ensure!(
                (1..=50).contains(&policy.max_attempts),
                "policy {name}: max_attempts must be 1..=50"
            );
            ensure!(
                policy.retry_after_cap_seconds >= 1,
                "policy {name}: retry_after_cap_seconds"
            );
        }

        let mut credentials = BTreeMap::new();
        for (name, credential) in &config.credentials {
            vcapture::validate_token("credential alias", name, 64)?;
            let header = http::HeaderName::from_bytes(credential.header.as_bytes())
                .context("invalid credential header name")?;
            ensure!(
                !matches!(
                    header.as_str(),
                    "host"
                        | "content-length"
                        | "transfer-encoding"
                        | "connection"
                        | "user-agent"
                        | "cookie"
                ) && !header.as_str().starts_with("x-vproxy"),
                "credential {name} cannot use header {}",
                header.as_str()
            );
            let secret = read_private(&credential.value_file, "credential")?;
            let value = Secret(format!("{}{}", credential.prefix, secret));
            let loaded = LoadedCredential {
                header,
                value,
                raw: Secret(secret),
            };
            loaded.header_value()?;
            credentials.insert(name.clone(), loaded);
        }

        let mut test_cas = BTreeMap::new();
        for (alias, target) in &config.targets {
            vcapture::validate_token("target alias", alias, 64)?;
            validate_host(&target.host)?;
            for host in &target.redirect_hosts {
                validate_host(host)?;
            }
            ensure!(target.port != 0, "target {alias}: port required");
            ensure!(
                !target.allowed_methods.is_empty(),
                "target {alias}: allowed_methods required"
            );
            ensure!(
                !target.allowed_path_prefixes.is_empty(),
                "target {alias}: allowed_path_prefixes required"
            );
            for prefix in &target.allowed_path_prefixes {
                vcapture::page::validate_relative_path(prefix)
                    .with_context(|| format!("target {alias}: path prefix"))?;
                ensure!(
                    !prefix.contains('?'),
                    "target {alias}: path prefix cannot contain a query"
                );
            }
            ensure!(
                target.max_redirects <= 10,
                "target {alias}: max_redirects must be <= 10"
            );
            ensure!(
                target.max_concurrency >= 1,
                "target {alias}: max_concurrency must be positive"
            );
            ensure!(
                target.rate_limit.requests_per_second > 0.0
                    && target.rate_limit.requests_per_second <= 10_000.0
                    && target.rate_limit.burst >= 1,
                "target {alias}: invalid rate limit"
            );
            let t = &target.timeouts;
            ensure!(
                [
                    t.dns_ms,
                    t.connect_ms,
                    t.tls_ms,
                    t.header_ms,
                    t.idle_ms,
                    t.total_ms
                ]
                .iter()
                .all(|ms| (1..=600_000).contains(ms)),
                "target {alias}: timeouts must be 1..=600000 ms"
            );
            if let Some(credential) = &target.credential {
                ensure!(
                    credentials.contains_key(credential),
                    "target {alias}: unknown credential alias"
                );
            }
            let test_only = target.scheme == Scheme::Http
                || !target.allow_private_cidrs.is_empty()
                || !target.test_resolve.is_empty()
                || target.test_ca_file.is_some();
            if test_only && !config.dangerous_local_test_mode {
                bail!(
                    "target {alias}: plaintext http, private destinations, test DNS and test CAs require dangerous_local_test_mode"
                );
            }
            if let Some(path) = &target.test_ca_file {
                let pem = std::fs::read(path).context("read test CA file")?;
                let certs =
                    pingora::tls::x509::X509::stack_from_pem(&pem).context("parse test CA")?;
                ensure!(!certs.is_empty(), "test CA file is empty");
                test_cas.insert(alias.clone(), std::sync::Arc::new(certs.into_boxed_slice()));
            }
        }

        if let Some(runner) = &config.listen.runner_egress {
            let target = config
                .targets
                .get(&runner.target)
                .context("listen.runner_egress.target is not a configured target")?;
            ensure!(
                target.scheme == Scheme::Https,
                "listen.runner_egress tunnels only https targets"
            );
            ensure!(
                runner.tls.is_some() || config.dangerous_local_test_mode,
                "listen.runner_egress needs tls unless dangerous_local_test_mode is set"
            );
            ensure!(
                config.capture_policies.contains_key(&runner.capture_policy),
                "listen.runner_egress.capture_policy is not configured"
            );
            ensure!(
                config.user_agent_profiles.contains_key(&runner.user_agent_profile),
                "listen.runner_egress.user_agent_profile is not configured"
            );
        }

        let mut templates = BTreeMap::new();
        for document in &config.templates {
            let set = InstructionSet::parse(document)
                .map_err(|e| anyhow::anyhow!("template {}: {e}", document.template))?;
            ensure!(
                templates.insert(document.template.clone(), set).is_none(),
                "duplicate template {}",
                document.template
            );
        }
        ensure!(
            !templates.is_empty(),
            "at least one instruction template is required"
        );

        Ok(Self {
            config,
            credentials,
            templates,
            test_cas,
            nats_token,
        })
    }
}

fn validate_subject(subject: &str) -> Result<()> {
    ensure!(
        subject.len() <= 256
            && subject.split('.').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
            }),
        "expected exact NATS subject without wildcards"
    );
    Ok(())
}

fn validate_host(host: &str) -> Result<()> {
    ensure!(
        !host.is_empty()
            && host.len() <= 253
            && host.parse::<IpAddr>().is_err()
            && host.contains('.')
            && host.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            }),
        "host `{host}` must be a lowercase DNS name (not an IP literal)"
    );
    Ok(())
}

pub fn parse_status_range(range: &str) -> Result<(u16, u16)> {
    let (low, high) = range.split_once('-').unwrap_or((range, range));
    let low: u16 = low.trim().parse().context("status range")?;
    let high: u16 = high.trim().parse().context("status range")?;
    ensure!(
        (100..=599).contains(&low) && low <= high && high <= 599,
        "invalid status range {range}"
    );
    Ok((low, high))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> Config {
        serde_json::from_str(include_str!("../examples/vproxy.example.json")).unwrap()
    }

    /// The example references secret files that do not exist here; drop them.
    fn without_secrets(mut config: Config) -> Config {
        config.credentials.clear();
        for target in config.targets.values_mut() {
            target.credential = None;
        }
        config
    }

    #[test]
    fn example_config_loads() {
        let loaded = Loaded::from_config(without_secrets(example())).unwrap();
        assert!(loaded.templates.contains_key(&TemplateRef::fetch_page()));
        assert!(!loaded.config.dangerous_local_test_mode);
    }

    #[test]
    fn test_only_settings_need_the_explicit_flag() {
        let mut config = without_secrets(example());
        let target = config.targets.get_mut("sec-edgar").unwrap();
        target
            .test_resolve
            .insert("www.sec.gov".into(), "127.0.0.1".parse().unwrap());
        let error = Loaded::from_config(config.clone()).unwrap_err().to_string();
        assert!(error.contains("dangerous_local_test_mode"), "{error}");
        let mut config = without_secrets(example());
        config
            .targets
            .get_mut("sec-edgar")
            .unwrap()
            .allow_private_cidrs = vec!["10.0.0.0/8".parse().unwrap()];
        assert!(Loaded::from_config(config).is_err());
        let mut config = without_secrets(example());
        config.targets.get_mut("sec-edgar").unwrap().scheme = Scheme::Http;
        assert!(Loaded::from_config(config).is_err());
    }

    #[test]
    fn origins_must_be_dns_names_and_templates_supported() {
        let mut config = without_secrets(example());
        config.targets.get_mut("sec-edgar").unwrap().host = "169.254.169.254".into();
        assert!(Loaded::from_config(config).is_err());
        let mut config = without_secrets(example());
        config.templates[0].steps = vec![serde_json::json!({"op": "script", "source": "x"})];
        assert!(Loaded::from_config(config).is_err());
        let mut config = without_secrets(example());
        config.staging.url = "s3://bucket".into();
        config.limits.buffer_bytes_per_capture = 1024 * 1024;
        assert!(Loaded::from_config(config).is_err(), "S3 multipart floor");
    }
}

//! Pure policy checks applied at every hop. No IO.
use crate::config::{CapturePolicy, Scheme, TargetConfig, parse_status_range};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, SystemTime};
use vcapture::capture::HeaderField;

/// A hop destination derived from operator configuration, never from a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HopUrl {
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    /// Origin-relative path and query (validated by vcapture).
    pub path_and_query: String,
}

impl HopUrl {
    pub fn authority(&self) -> String {
        let default = matches!(
            (self.scheme, self.port),
            (Scheme::Https, 443) | (Scheme::Http, 80)
        );
        if default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    /// Safe recorded form: no userinfo, no fragment (neither can exist here).
    pub fn to_url_string(&self) -> String {
        format!(
            "{}://{}{}",
            self.scheme.as_str(),
            self.authority(),
            self.path_and_query
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied(pub String);

impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn deny<T>(reason: impl Into<String>) -> Result<T, Denied> {
    Err(Denied(reason.into()))
}

pub fn path_allowed(target: &TargetConfig, path: &str) -> bool {
    let route = path.split_once('?').map_or(path, |(route, _)| route);
    target.allowed_path_prefixes.iter().any(|prefix| {
        route == prefix
            || (route.starts_with(prefix.as_str())
                && (prefix.ends_with('/') || route.as_bytes().get(prefix.len()) == Some(&b'/')))
    })
}

/// First hop: the job's validated relative path under the target's origin.
pub fn requested_url(target: &TargetConfig, path: &str) -> Result<HopUrl, Denied> {
    vcapture::page::validate_relative_path(path).map_err(|e| Denied(e.to_string()))?;
    if !path_allowed(target, path) {
        return deny("path is outside the target's allowed prefixes");
    }
    Ok(HopUrl {
        scheme: target.scheme,
        host: target.host.clone(),
        port: target.port,
        path_and_query: path.to_owned(),
    })
}

/// Validates a `Location` against the same target policy as the first hop.
/// Only the target host and its configured redirect hosts, on the target's
/// scheme and port, under the allowed path prefixes. No userinfo, no
/// scheme change (so never an https → http downgrade), no IP literals.
pub fn resolve_redirect(
    current: &HopUrl,
    location: &str,
    target: &TargetConfig,
) -> Result<HopUrl, Denied> {
    if location.len() > 4096 || location.bytes().any(|b| b.is_ascii_control()) {
        return deny("malformed Location header");
    }
    let base =
        url::Url::parse(&current.to_url_string()).map_err(|_| Denied("bad base URL".into()))?;
    let next = base
        .join(location)
        .map_err(|_| Denied("unparseable Location header".into()))?;
    if next.scheme() != target.scheme.as_str() {
        return deny("redirect changes scheme");
    }
    if !next.username().is_empty() || next.password().is_some() {
        return deny("redirect carries userinfo");
    }
    let host = match next.host() {
        Some(url::Host::Domain(host)) => host.to_ascii_lowercase(),
        Some(_) => return deny("redirect to an IP literal"),
        None => return deny("redirect without host"),
    };
    if host != target.host && !target.redirect_hosts.contains(&host) {
        return deny("redirect host is outside the target alias");
    }
    if next.port_or_known_default() != Some(target.port) {
        return deny("redirect changes port");
    }
    let mut path_and_query = next.path().to_owned();
    if let Some(query) = next.query() {
        path_and_query.push('?');
        path_and_query.push_str(query);
    }
    vcapture::page::validate_relative_path(&path_and_query)
        .map_err(|e| Denied(format!("redirect path: {e}")))?;
    if !path_allowed(target, &path_and_query) {
        return deny("redirect path is outside the target's allowed prefixes");
    }
    Ok(HopUrl {
        scheme: target.scheme,
        host,
        port: target.port,
        path_and_query,
    })
}

/// Addresses that are never valid public egress destinations unless a target
/// explicitly allows them (local tests only).
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return forbidden_v4(v4);
            }
            let segments = v6.segments();
            // NAT64 well-known prefix 64:ff9b::/96 embeds an IPv4 address.
            if segments[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                let [a, b] = segments[6].to_be_bytes();
                let [c, d] = segments[7].to_be_bytes();
                return forbidden_v4(Ipv4Addr::new(a, b, c, d));
            }
            forbidden_v6(v6)
        }
    }
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_multicast()
        || a == 0
        || (a == 100 && (64..=127).contains(&b)) // shared address space (CGNAT)
        || (a == 192 && b == 0 && c == 0) // IETF protocol assignments
        || (a == 192 && b == 88 && c == 99) // 6to4 relay anycast
        || (a == 198 && (18..=19).contains(&b)) // benchmarking
        || a >= 240 // reserved + broadcast
}

fn forbidden_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00 // unique local
        || (s[0] & 0xffc0) == 0xfe80 // link local
        || (s[0] & 0xffc0) == 0xfec0 // site local (deprecated)
        || (s[0] == 0x2001 && s[1] < 0x0200) // IETF protocol assignments incl. Teredo
        || (s[0] == 0x2001 && s[1] == 0x0db8) // documentation
        || s[0] == 0x2002 // 6to4
        || (s[0] == 0x0100 && s[1..4] == [0, 0, 0]) // discard-only
        || s[..6] == [0, 0, 0, 0, 0, 0] // IPv4-compatible (deprecated)
}

pub fn destination_allowed(target: &TargetConfig, ip: IpAddr) -> bool {
    !is_forbidden_ip(ip)
        || target
            .allow_private_cidrs
            .iter()
            .any(|net| net.contains(&ip))
}

pub fn status_captured(policy: &CapturePolicy, status: u16) -> bool {
    policy.capture_statuses.iter().any(|range| {
        parse_status_range(range).is_ok_and(|(low, high)| (low..=high).contains(&status))
    })
}

/// Media type without parameters, lowercase.
pub fn media_type(content_type: &str) -> String {
    content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

pub fn content_type_allowed(policy: &CapturePolicy, content_type: Option<&str>) -> bool {
    let Some(content_type) = content_type else {
        return false;
    };
    let media = media_type(content_type);
    policy.content_types.iter().any(|allowed| {
        allowed == &media
            || allowed
                .strip_suffix("/*")
                .is_some_and(|kind| media.split('/').next() == Some(kind))
    })
}

/// Response headers that must never be recorded verbatim.
const REDACT_ALWAYS: &[&str] = &[
    "set-cookie",
    "set-cookie2",
    "authorization",
    "proxy-authorization",
    "cookie",
];
pub const REDACTED_VALUE: &str = "[redacted by vproxy]";

/// Converts upstream response headers into the recorded form: lowercase names,
/// ISO-8859-1 values, `Transfer-Encoding` dropped (recorded bytes are already
/// transfer-decoded), session cookies redacted, and any header whose value
/// echoes a configured secret redacted.
pub fn record_headers(
    headers: &[(String, Vec<u8>)],
    secrets: &[&str],
) -> (Vec<HeaderField>, Vec<String>) {
    let mut recorded = Vec::with_capacity(headers.len());
    let mut redacted = Vec::new();
    for (name, value) in headers {
        let name = name.to_ascii_lowercase();
        if name == "transfer-encoding" {
            continue;
        }
        let value = vcapture::latin1_decode(value);
        let leaks = secrets.iter().any(|s| s.len() >= 8 && value.contains(s));
        if REDACT_ALWAYS.contains(&name.as_str()) || leaks {
            if !redacted.contains(&name) {
                redacted.push(name.clone());
            }
            recorded.push(HeaderField(name, REDACTED_VALUE.into()));
        } else {
            recorded.push(HeaderField(name, value));
        }
    }
    (recorded, redacted)
}

pub fn header<'a>(headers: &'a [(String, Vec<u8>)], name: &str) -> Option<&'a [u8]> {
    headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_slice())
}

/// `Retry-After` as delta-seconds or an HTTP-date, relative to `now`.
pub fn retry_after(value: &[u8], now: SystemTime) -> Option<Duration> {
    let value = std::str::from_utf8(value).ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let when = httpdate::parse_http_date(value).ok()?;
    Some(when.duration_since(now).unwrap_or(Duration::ZERO))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::config::{RateLimit, Timeouts};

    pub(crate) fn target() -> TargetConfig {
        TargetConfig {
            scheme: Scheme::Https,
            host: "docs.example.org".into(),
            port: 443,
            redirect_hosts: vec!["cdn.example.org".into()],
            allowed_path_prefixes: vec!["/filings".into(), "/static/".into()],
            allowed_methods: vec![vcapture::page::PageMethod::Get],
            max_redirects: 3,
            credential: None,
            max_concurrency: 2,
            rate_limit: RateLimit {
                requests_per_second: 5.0,
                burst: 5,
            },
            timeouts: Timeouts {
                dns_ms: 1,
                connect_ms: 1,
                tls_ms: 1,
                header_ms: 1,
                idle_ms: 1,
                total_ms: 1,
            },
            allow_private_cidrs: vec![],
            test_resolve: Default::default(),
            test_ca_file: None,
        }
    }

    #[test]
    fn path_prefixes_are_segment_aware() {
        let t = target();
        assert!(requested_url(&t, "/filings").is_ok());
        assert!(requested_url(&t, "/filings/2026/a.html?x=1").is_ok());
        assert!(requested_url(&t, "/static/app.js").is_ok());
        assert!(requested_url(&t, "/filings-private").is_err());
        assert!(requested_url(&t, "/admin").is_err());
        assert!(requested_url(&t, "/filings/../admin").is_err());
        assert_eq!(
            requested_url(&t, "/filings/a").unwrap().to_url_string(),
            "https://docs.example.org/filings/a"
        );
    }

    #[test]
    fn redirects_are_rechecked_against_the_target() {
        let t = target();
        let here = requested_url(&t, "/filings/a").unwrap();
        let ok = |loc: &str| resolve_redirect(&here, loc, &t);
        assert_eq!(
            ok("/filings/b?p=2").unwrap().path_and_query,
            "/filings/b?p=2"
        );
        assert_eq!(ok("b").unwrap().path_and_query, "/filings/b");
        assert_eq!(
            ok("https://cdn.example.org/static/x").unwrap().host,
            "cdn.example.org"
        );
        assert_eq!(
            ok("https://DOCS.example.org/filings/c#frag")
                .unwrap()
                .path_and_query,
            "/filings/c"
        );
        for denied in [
            "http://docs.example.org/filings/a",      // downgrade
            "https://evil.example/filings/a",         // foreign host
            "https://docs.example.org.evil.example/", // suffix trick
            "https://user:pw@docs.example.org/filings/a",
            "https://docs.example.org:8443/filings/a", // port change
            "https://127.0.0.1/filings/a",             // IP literal
            "https://[::1]/filings/a",
            "https://169.254.169.254/latest/meta-data",
            "/admin",
            "/filings/%2e%2e/admin",
            "//evil.example/filings/a",
            "gopher://docs.example.org/filings",
            "file:///etc/passwd",
            "/filings/a\r\nX-Injected: 1",
        ] {
            assert!(ok(denied).is_err(), "{denied} must be denied");
        }
    }

    #[test]
    fn private_and_reserved_addresses_are_forbidden() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "192.0.0.8",
            "198.18.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "203.0.113.5",
            "::1",
            "::",
            "fc00::1",
            "fd12::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "64:ff9b::a9fe:a9fe",
            "2001:db8::1",
            "2002:7f00:1::1",
            "2001::1",
            "::127.0.0.1",
        ] {
            assert!(
                is_forbidden_ip(ip.parse().unwrap()),
                "{ip} must be forbidden"
            );
        }
        for ip in [
            "93.184.216.34",
            "1.1.1.1",
            "2606:4700:4700::1111",
            "64:ff9b::101:101",
        ] {
            assert!(!is_forbidden_ip(ip.parse().unwrap()), "{ip} is public");
        }
        let mut t = target();
        assert!(!destination_allowed(&t, "127.0.0.1".parse().unwrap()));
        t.allow_private_cidrs = vec!["127.0.0.0/8".parse().unwrap()];
        assert!(destination_allowed(&t, "127.0.0.1".parse().unwrap()));
        assert!(!destination_allowed(&t, "10.0.0.1".parse().unwrap()));
    }

    #[test]
    fn recorded_headers_drop_framing_and_redact_secrets() {
        let secret = "sk-live-0123456789";
        let headers = vec![
            ("Content-Type".into(), b"text/html".to_vec()),
            ("Transfer-Encoding".into(), b"chunked".to_vec()),
            ("Set-Cookie".into(), b"session=abc".to_vec()),
            ("X-Echo".into(), format!("Bearer {secret}").into_bytes()),
            ("X-Bytes".into(), vec![0xe9]),
        ];
        let (recorded, redacted) = record_headers(&headers, &[secret]);
        assert_eq!(
            recorded[0],
            HeaderField("content-type".into(), "text/html".into())
        );
        assert!(recorded.iter().all(|h| h.0 != "transfer-encoding"));
        assert!(recorded.iter().all(|h| !h.1.contains(secret)));
        assert_eq!(redacted, vec!["set-cookie".to_owned(), "x-echo".to_owned()]);
        assert_eq!(recorded.last().unwrap().1, "\u{e9}");
    }

    #[test]
    fn statuses_types_and_retry_after() {
        let policy = CapturePolicy {
            max_response_bytes: 10,
            capture_statuses: vec!["200-299".into(), "404".into()],
            content_types: vec!["text/html".into(), "application/*".into()],
            follow_redirects: true,
            max_attempts: 3,
            retry_after_cap_seconds: 60,
            backoff_base_ms: 100,
        };
        assert!(status_captured(&policy, 204) && status_captured(&policy, 404));
        assert!(!status_captured(&policy, 500) && !status_captured(&policy, 301));
        assert!(content_type_allowed(
            &policy,
            Some("text/html; charset=utf-8")
        ));
        assert!(content_type_allowed(&policy, Some("Application/JSON")));
        assert!(!content_type_allowed(&policy, Some("image/png")));
        assert!(!content_type_allowed(&policy, None));
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert_eq!(retry_after(b"120", now), Some(Duration::from_secs(120)));
        let later = httpdate::fmt_http_date(now + Duration::from_secs(30));
        assert_eq!(
            retry_after(later.as_bytes(), now),
            Some(Duration::from_secs(30))
        );
        assert_eq!(retry_after(b"soon", now), None);
    }
}

//! DNS resolution with destination pinning.
//!
//! vproxy resolves a hop's host itself, checks *every* returned address, and
//! hands Pingora the exact validated socket address. Pingora never resolves
//! names, so a rebinding answer between check and connect cannot redirect the
//! connection, and pooled connections are keyed by the validated IP.
use crate::{config::TargetConfig, policy};
use async_trait::async_trait;
use std::{
    io,
    net::{IpAddr, SocketAddr},
};

#[async_trait]
pub trait Resolver: Send + Sync + 'static {
    async fn resolve(&self, host: &str) -> io::Result<Vec<IpAddr>>;
}

/// The operating system resolver (getaddrinfo on tokio's blocking pool).
pub struct SystemResolver;

#[async_trait]
impl Resolver for SystemResolver {
    async fn resolve(&self, host: &str) -> io::Result<Vec<IpAddr>> {
        Ok(tokio::net::lookup_host((host, 0))
            .await?
            .map(|addr| addr.ip())
            .collect())
    }
}

#[derive(Debug)]
pub enum ResolveError {
    /// Policy rejected the answer; retrying will not help.
    Denied(String),
    /// Lookup failed or timed out; may succeed later.
    Unavailable(String),
}

pub async fn select_destination(
    resolver: &dyn Resolver,
    target: &TargetConfig,
    host: &str,
    port: u16,
) -> Result<SocketAddr, ResolveError> {
    let addresses = match target.test_resolve.get(host) {
        Some(ip) => vec![*ip],
        None => match tokio::time::timeout(target.timeouts.dns(), resolver.resolve(host)).await {
            Ok(Ok(addresses)) => addresses,
            Ok(Err(error)) => {
                return Err(ResolveError::Unavailable(format!(
                    "DNS lookup failed: {}",
                    error.kind()
                )));
            }
            Err(_) => return Err(ResolveError::Unavailable("DNS lookup timed out".into())),
        },
    };
    if addresses.is_empty() {
        return Err(ResolveError::Unavailable(
            "DNS returned no addresses".into(),
        ));
    }
    // A single forbidden answer poisons the whole set: mixing a public and a
    // private record is a classic rebinding/SSRF trick.
    if let Some(bad) = addresses
        .iter()
        .find(|ip| !policy::destination_allowed(target, **ip))
    {
        return Err(ResolveError::Denied(format!(
            "{host} resolves to a forbidden address ({})",
            classify(*bad)
        )));
    }
    Ok(SocketAddr::new(addresses[0], port))
}

/// Coarse label for logs/failures; avoids echoing internal addresses verbatim.
fn classify(ip: IpAddr) -> &'static str {
    match ip {
        IpAddr::V4(v4) if v4.is_loopback() => "loopback",
        IpAddr::V6(v6) if v6.is_loopback() => "loopback",
        IpAddr::V4(v4) if v4.is_private() => "private",
        IpAddr::V4(v4) if v4.is_link_local() => "link-local",
        _ => "reserved",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Scripted resolver: each lookup pops the next answer for that host.
    pub struct ScriptedResolver(pub std::sync::Mutex<HashMap<String, Vec<Vec<IpAddr>>>>);

    #[async_trait]
    impl Resolver for ScriptedResolver {
        async fn resolve(&self, host: &str) -> io::Result<Vec<IpAddr>> {
            let mut answers = self.0.lock().unwrap();
            let queue = answers
                .get_mut(host)
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            Ok(if queue.len() > 1 {
                queue.remove(0)
            } else {
                queue[0].clone()
            })
        }
    }

    fn ips(list: &[&str]) -> Vec<IpAddr> {
        list.iter().map(|s| s.parse().unwrap()).collect()
    }

    #[tokio::test]
    async fn rebinding_and_mixed_answers_are_denied() {
        let target = crate::policy::tests::target();
        let resolver = ScriptedResolver(std::sync::Mutex::new(HashMap::from([
            // First answer public, second (rebinding) private.
            (
                "docs.example.org".to_owned(),
                vec![ips(&["93.184.216.34"]), ips(&["127.0.0.1"])],
            ),
            (
                "mixed.example.org".to_owned(),
                vec![ips(&["93.184.216.34", "10.0.0.5"])],
            ),
            (
                "meta.example.org".to_owned(),
                vec![ips(&["169.254.169.254"])],
            ),
        ])));
        let first = select_destination(&resolver, &target, "docs.example.org", 443)
            .await
            .unwrap();
        assert_eq!(first, "93.184.216.34:443".parse().unwrap());
        // Each hop re-resolves and re-checks; the rebound answer is refused.
        assert!(matches!(
            select_destination(&resolver, &target, "docs.example.org", 443).await,
            Err(ResolveError::Denied(_))
        ));
        assert!(matches!(
            select_destination(&resolver, &target, "mixed.example.org", 443).await,
            Err(ResolveError::Denied(_))
        ));
        assert!(matches!(
            select_destination(&resolver, &target, "meta.example.org", 443).await,
            Err(ResolveError::Denied(_))
        ));
        assert!(matches!(
            select_destination(&resolver, &target, "missing.example.org", 443).await,
            Err(ResolveError::Unavailable(_))
        ));
    }
}

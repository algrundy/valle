use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Local process-health marker used by Kubernetes probes. It deliberately has
/// no NATS, Snoop, database, or MinIO dependency.
pub struct HealthFile {
    path: PathBuf,
}

impl HealthFile {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub async fn mark_healthy(&self) -> anyhow::Result<()> {
        if let Some(parent) = self.path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let timestamp = unix_seconds()?.to_string();
        let temporary = self
            .path
            .with_extension(format!("tmp-{}", std::process::id()));
        tokio::fs::write(&temporary, timestamp).await?;
        tokio::fs::rename(temporary, &self.path).await?;
        Ok(())
    }

    pub async fn mark_stopped(&self) -> anyhow::Result<()> {
        match tokio::fs::remove_file(&self.path).await {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn check(path: &Path, maximum_age: Duration) -> anyhow::Result<()> {
        anyhow::ensure!(
            !maximum_age.is_zero(),
            "health maximum age must be positive"
        );
        let value = tokio::fs::read_to_string(path).await?;
        let last_healthy: u64 = value.trim().parse()?;
        let age = unix_seconds()?.saturating_sub(last_healthy);
        anyhow::ensure!(
            age <= maximum_age.as_secs(),
            "worker health marker is stale"
        );
        Ok(())
    }

    /// Checks whether the resident Sact service should be sent new work.
    ///
    /// This keeps Kubernetes and Sact decoupled: Vworker remains the pod
    /// orchestrator, while the service only exposes its ordinary localhost
    /// health contract.
    pub async fn check_native_service_readiness() -> anyhow::Result<()> {
        check_native_service("VWORKER_NATIVE_SERVICE_READINESS_PATH", "ready").await
    }

    /// Checks whether the resident Sact service is still alive.
    ///
    /// Readiness and liveness answer different questions and belong on
    /// different probes. A service whose backend is briefly away is unready
    /// but perfectly alive, and restarting it would turn an outage into a
    /// restart loop. A service whose event loop has wedged is the opposite: it
    /// holds its port, fails readiness forever, and nothing ever restarts it —
    /// so the pod sits permanently unready with no way out. Answering liveness
    /// from the service's own `/health/live` is what closes that second case.
    pub async fn check_native_service_liveness() -> anyhow::Result<()> {
        check_native_service("VWORKER_NATIVE_SERVICE_LIVENESS_PATH", "alive").await
    }
}

async fn check_native_service(path_variable: &str, expectation: &str) -> anyhow::Result<()> {
    let base = std::env::var("VWORKER_NATIVE_SERVICE_URL")?;
    let path = std::env::var(path_variable)?;
    let endpoint = native_service_endpoint(&base, &path)?;
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()?
        .get(endpoint)
        .send()
        .await?;
    anyhow::ensure!(
        response.status().is_success(),
        "native service is not {expectation}: HTTP {}",
        response.status()
    );
    Ok(())
}

fn native_service_endpoint(base: &str, path: &str) -> anyhow::Result<reqwest::Url> {
    anyhow::ensure!(
        path.starts_with('/'),
        "native service readiness path must be absolute"
    );
    let mut endpoint = reqwest::Url::parse(base)?;
    anyhow::ensure!(
        endpoint.scheme() == "http",
        "native service health endpoint must use pod-local HTTP"
    );
    let loopback = endpoint.host_str().is_some_and(|host| {
        // A URL renders an IPv6 host bracketed; `IpAddr` does not parse those.
        let host = host.trim_start_matches('[').trim_end_matches(']');
        host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    });
    anyhow::ensure!(
        loopback,
        "native service health endpoint must be loopback-only"
    );
    anyhow::ensure!(
        endpoint.username().is_empty() && endpoint.password().is_none(),
        "native service health endpoint cannot contain credentials"
    );
    endpoint.set_path(path);
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    Ok(endpoint)
}

fn unix_seconds() -> anyhow::Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_is_local_freshness_not_remote_dependency_state() -> anyhow::Result<()> {
        let path = std::env::temp_dir().join(format!("vworker-health-test-{}", std::process::id()));
        let health = HealthFile::new(&path);
        health.mark_healthy().await?;
        HealthFile::check(&path, Duration::from_secs(1)).await?;
        health.mark_stopped().await?;
        assert!(
            HealthFile::check(&path, Duration::from_secs(1))
                .await
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn native_service_health_is_confined_to_loopback() -> anyhow::Result<()> {
        let endpoint = native_service_endpoint("http://127.0.0.1:8080", "/health/ready")?;
        assert_eq!(endpoint.as_str(), "http://127.0.0.1:8080/health/ready");
        assert!(native_service_endpoint("http://service:8080", "/health/ready").is_err());
        assert!(native_service_endpoint("https://127.0.0.1:8080", "/health/ready").is_err());
        assert!(native_service_endpoint("http://127.0.0.1:8080", "health/ready").is_err());
        Ok(())
    }
}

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
}

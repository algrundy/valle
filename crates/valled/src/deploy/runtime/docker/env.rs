use std::{collections::BTreeMap, path::PathBuf};

use uuid::Uuid;
use valle_core::components::HostCapability;

use crate::proto::deploy::{DeployedRunner, DeploymentPlan};

use super::config::DockerRuntimeConfig;

pub(crate) struct WorkerEnvironment(BTreeMap<String, String>);

impl WorkerEnvironment {
    pub fn new(
        config: &DockerRuntimeConfig,
        deployment: &DeploymentPlan,
        runner: &DeployedRunner,
        instance_name: &str,
        replica: u32,
    ) -> Self {
        let mut values = BTreeMap::from([
            (
                "VWORKER_PLAN_STORE".into(),
                runner.object.store_id().to_owned(),
            ),
            (
                "VWORKER_PLAN_BUCKET".into(),
                runner.object.bucket().to_owned(),
            ),
            (
                "VWORKER_PLAN_KEY".into(),
                runner.object.object_key().to_owned(),
            ),
            (
                "VWORKER_PLAN_BLAKE3".into(),
                runner.object.digest().hex().to_owned(),
            ),
            (
                "VWORKER_DEPLOYMENT_ID".into(),
                deployment.deployment_id.to_string(),
            ),
            ("VWORKER_INSTANCE_ID".into(), instance_name.to_owned()),
            // Event-driven runtime status (see `valle_core::runtime_status`)
            // needs to know what kind of runtime it is running under and its
            // own identity; a worker must never infer these by parsing its
            // own container name.
            ("VWORKER_RUNTIME_KIND".into(), "docker".into()),
            ("VWORKER_INSTANCE_NAME".into(), instance_name.to_owned()),
            ("VWORKER_REPLICA".into(), replica.to_string()),
            (
                "VWORKER_MINIO_READ_ROUTES".into(),
                config.minio_read_routes.clone(),
            ),
            ("VWORKER_OUTPUT_STORE".into(), config.output_store.clone()),
            ("VWORKER_OUTPUT_BUCKET".into(), config.output_bucket.clone()),
            (
                "VWORKER_DESCRIPTOR_KEYS_JSON".into(),
                config.descriptor_keys_json.clone(),
            ),
            (
                "MINIO_ENDPOINT".into(),
                config.container_minio_endpoint.clone(),
            ),
            ("MINIO_REGION".into(), config.minio_region.clone()),
            ("MINIO_ACCESS_KEY".into(), config.minio_access_key.clone()),
            ("MINIO_SECRET_KEY".into(), config.minio_secret_key.clone()),
            (
                "MINIO_ALLOW_HTTP".into(),
                config.minio_allow_http.to_string(),
            ),
            ("NATS_URL".into(), config.container_nats_url.clone()),
        ]);

        insert_capability(
            &mut values,
            runner,
            HostCapability::ReadClickhouse,
            "VWORKER_CLICKHOUSE_URL",
            config.clickhouse_url.as_deref(),
        );
        insert_capability(
            &mut values,
            runner,
            HostCapability::ReadPostgres,
            "VWORKER_POSTGRES_URL",
            config.postgres_url.as_deref(),
        );
        Self(values)
    }

    #[cfg(test)]
    pub(crate) fn from_values(values: BTreeMap<String, String>) -> Self {
        Self(values)
    }
}

fn insert_capability(
    values: &mut BTreeMap<String, String>,
    runner: &DeployedRunner,
    capability: HostCapability,
    variable: &str,
    value: Option<&str>,
) {
    let required = runner
        .plan
        .bindings
        .iter()
        .any(|binding| binding.capabilities.contains(&capability));
    if required && let Some(value) = value {
        values.insert(variable.to_owned(), value.to_owned());
    }
}

pub(crate) struct EnvironmentFile {
    pub path: PathBuf,
}

impl EnvironmentFile {
    pub fn write(instance_name: &str, environment: &WorkerEnvironment) -> anyhow::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("valled-{instance_name}-{}.env", Uuid::now_v7()));
        let mut body = String::new();
        for (key, value) in &environment.0 {
            anyhow::ensure!(
                !value.contains('\n') && !value.contains('\r'),
                "environment value for {key} contains a line break"
            );
            body.push_str(key);
            body.push('=');
            body.push_str(value);
            body.push('\n');
        }
        std::fs::write(&path, body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(Self { path })
    }
}

impl Drop for EnvironmentFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

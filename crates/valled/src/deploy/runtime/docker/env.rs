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
    ) -> anyhow::Result<Self> {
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

        if let Some(service) = &runner.service {
            service.validate_for(
                deployment.deployment_id,
                &deployment.world_id,
                &runner.plan.tram_id,
            )?;
            values.insert("VWORKER_RUNTIME_LANE".into(), "service".into());
            values.insert("VWORKER_SERVICE_ID".into(), service.service_id.clone());
            if !service.sealed_resources.is_empty() {
                values.insert(
                    "VWORKER_SEALED_RESOURCES_JSON".into(),
                    serde_json::to_string(&service.sealed_resources)?,
                );
                values.insert(
                    "VWORKER_SERVICE_IDENTITY_FILE".into(),
                    config.container_service_identity_file.clone(),
                );
            }
        } else {
            // Resident database services receive sealed resource bundles;
            // legacy host clients remain available only to pooled system
            // runners during the migration.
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
        }
        Ok(Self(values))
    }

    #[cfg(test)]
    pub(crate) fn from_values(values: BTreeMap<String, String>) -> Self {
        Self(values)
    }

    #[cfg(test)]
    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }
}

pub(crate) fn service_identity_mount(
    config: &DockerRuntimeConfig,
    runner: &DeployedRunner,
) -> anyhow::Result<Option<String>> {
    let Some(service) = &runner.service else {
        return Ok(None);
    };
    if service.sealed_resources.is_empty() {
        return Ok(None);
    }
    let source = config.service_identity_file.as_ref().ok_or_else(|| {
        anyhow::anyhow!(
            "service `{}` has sealed resources but VALLED_SERVICE_IDENTITY_FILE is not configured",
            service.service_id
        )
    })?;
    anyhow::ensure!(
        source.is_absolute() && source.is_file(),
        "service identity file `{}` is not an existing absolute file",
        source.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(source)?.permissions().mode();
        anyhow::ensure!(
            mode & 0o077 == 0,
            "service identity file `{}` must not be accessible by group or other users",
            source.display()
        );
    }
    let source = source.to_string_lossy();
    let target = &config.container_service_identity_file;
    anyhow::ensure!(
        target.starts_with('/')
            && !source
                .chars()
                .any(|character| matches!(character, ',' | '\n' | '\r'))
            && !target
                .chars()
                .any(|character| matches!(character, ',' | '\n' | '\r')),
        "service identity mount contains an unsafe path"
    );
    Ok(Some(format!(
        "type=bind,source={source},target={target},readonly"
    )))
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

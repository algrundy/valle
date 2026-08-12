use object_store::{
    ObjectStore, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder, path::Path,
};
use uuid::Uuid;
use virlang::{DeclarationKind as Kind, VirlangManifest};

use crate::deploy::{
    aux::{components, lane_plan, subsystem},
    container::{ContainerSpec, RetainedRole},
    deploy_config::{DeployedWorker, DeploymentConfig, DeploymentIntent, DeploymentReceipt},
};

pub struct Deployer {
    config: DeploymentConfig,
    plans: Box<dyn ObjectStore>,
}
impl Deployer {
    pub fn new(config: DeploymentConfig) -> anyhow::Result<Self> {
        let plans = AmazonS3Builder::new()
            .with_endpoint(&config.minio_endpoint)
            .with_bucket_name(&config.plan_bucket)
            .with_region(&config.minio_region)
            .with_access_key_id(&config.minio_access_key)
            .with_secret_access_key(&config.minio_secret_key)
            .with_allow_http(config.minio_allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?;
        Ok(Self {
            config,
            plans: Box::new(plans),
        })
    }

    pub async fn deploy(
        &self,
        manifest_digest: &str,
        manifest: &VirlangManifest,
    ) -> anyhow::Result<DeploymentReceipt> {
        let deployment_id = Uuid::now_v7();
        let subsystem = subsystem(manifest)?;
        let components = components(manifest);
        let mut workers = Vec::new();
        let mut retained_roles = Vec::new();
        let mut worker_plan_keys = Vec::new();
        for declaration in &manifest.declarations {
            match declaration.kind {
                Kind::Lane => {
                    let lane = declaration;
                    let input_subject = format!("virgil.systems.{}.{}.jobs", subsystem.id, lane.id);
                    let output_subject =
                        format!("virgil.systems.{}.{}.results", subsystem.id, lane.id);
                    let plan = lane_plan(
                        &subsystem.id,
                        subsystem
                            .text("scope")
                            .ok_or_else(|| anyhow::anyhow!("subsystem has no scope"))?,
                        lane,
                        &components,
                        &input_subject,
                        &output_subject,
                    )?;
                    let bytes = serde_json::to_vec(&plan)?;
                    let plan_digest = blake3::hash(&bytes).to_hex().to_string();
                    let plan_key = format!(
                        "deployments/{}/{}/{}.json",
                        subsystem.id, lane.id, plan_digest
                    );
                    self.publish_plan(&plan_key, &bytes).await?;
                    worker_plan_keys.push(plan_key.clone());
                    workers.push(DeployedWorker {
                        worker_id: lane.id.clone(),
                        worker_kind: "lane".into(),
                        minimum_replicas: lane
                            .number("minimum_replicas")
                            .ok_or_else(|| anyhow::anyhow!("lane has no minimum_replicas"))?,
                        maximum_replicas: lane
                            .number("maximum_replicas")
                            .ok_or_else(|| anyhow::anyhow!("lane has no maximum_replicas"))?,
                        desired_replicas: lane
                            .number("minimum_replicas")
                            .ok_or_else(|| anyhow::anyhow!("lane has no minimum_replicas"))?,
                        input_subject,
                        output_subject,
                        plan_bucket: self.config.plan_bucket.clone(),
                        plan_key,
                        plan_digest,
                        // Runtime instances are observed and reported by the external agent.
                        instances: Vec::new(),
                    });
                }
                Kind::Authority => retained_roles.push(RetainedRole {
                    id: declaration.id.clone(),
                    kind: "authority".into(),
                    minimum_replicas: 1,
                    maximum_replicas: declaration
                        .number("partitions")
                        .ok_or_else(|| anyhow::anyhow!("authority has no partitions"))?,
                }),
                Kind::Projector => retained_roles.push(RetainedRole {
                    id: declaration.id.clone(),
                    kind: "projector".into(),
                    minimum_replicas: 1,
                    maximum_replicas: declaration
                        .number("partitions")
                        .ok_or_else(|| anyhow::anyhow!("projector has no partitions"))?,
                }),
                _ => {}
            }
        }
        anyhow::ensure!(!workers.is_empty(), "manifest contains no deployable lanes");
        let intent = DeploymentIntent {
            schema_version: 1,
            deployment_id,
            manifest_digest: manifest_digest.to_owned(),
            container: ContainerSpec::dummy(
                &subsystem.id,
                &self.config.worker_image,
                worker_plan_keys,
            ),
            workers: workers.clone(),
        };
        self.publish_intent(&intent).await?;
        Ok(DeploymentReceipt {
            deployment_id,
            intent,
            workers,
            retained_roles,
        })
    }

    async fn publish_plan(&self, key: &str, bytes: &[u8]) -> anyhow::Result<()> {
        let result = self
            .plans
            .put_opts(
                &Path::parse(key)?,
                PutPayload::from(bytes.to_vec()),
                PutOptions {
                    mode: PutMode::Create,
                    ..Default::default()
                },
            )
            .await;
        match result {
            Ok(_) | Err(object_store::Error::AlreadyExists { .. }) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    async fn publish_intent(&self, intent: &DeploymentIntent) -> anyhow::Result<()> {
        let bytes = serde_json::to_vec(intent)?;
        let digest = blake3::hash(&bytes).to_hex().to_string();
        self.publish_plan(
            &format!(
                "deployment-intents/{}/{}.json",
                intent.deployment_id, digest
            ),
            &bytes,
        )
        .await
    }
}

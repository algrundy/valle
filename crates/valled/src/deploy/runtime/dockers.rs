//! The local Docker actuator.
//!
//! This is what turns a published runner plan into a running `vworker`
//! container on the same machine as the daemon. It deliberately drives the
//! `docker` CLI rather than linking a Docker API client: the local demo path
//! should be inspectable with the same commands an operator would type, and
//! every container it creates is discoverable with `docker ps --filter
//! label=valle.dev/deployment-id=...` when something goes wrong.
//!
//! Ordering is not an implementation detail here. `vworker` *looks up* its
//! JetStream stream and durable consumer at startup and exits if either is
//! missing, and every message it publishes — results, audit events, dead
//! letters — is a JetStream publish that waits for an ack. So the topology is
//! created first, and only then are containers started.

use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use async_nats::jetstream::stream::RetentionPolicy;
use async_trait::async_trait;
use serde_json::Value;
use tokio::process::Command;
use uuid::Uuid;
use valle_core::{
    components::HostCapability,
    plans::{InputTransport, OutputTransport, SystemRunnerPlan},
};

use crate::{
    deploy::{
        names::resource_name,
        runtime::{
            ExpectedInstance, InstanceProbe, RunnerHealth, RunnerInstance, RunnerOutcome,
            RuntimeActuator, RuntimeCleanup,
        },
    },
    proto::{
        aux::{boolean, optional, required},
        deploy::DeploymentPlan,
    },
};

// /// Label namespace. Every container this actuator creates carries all of
// /// these, so cleanup never has to guess at names.
// const LABEL_MANAGED_BY: &str = "valle.dev/managed-by";
// const LABEL_DEPLOYMENT: &str = "valle.dev/deployment-id";
// const LABEL_WORLD: &str = "valle.dev/world-id";
// const LABEL_RUNNER: &str = "valle.dev/runner-id";
// const LABEL_REPLICA: &str = "valle.dev/replica";
// const LABEL_PLAN_DIGEST: &str = "valle.dev/plan-digest";
// const MANAGED_BY: &str = "valled";
// pub const RUNS_STREAM: &str = "VALLE_RUNS";
// pub const COMMANDS_STREAM: &str = "VALLE_COMMANDS";
// pub const DEAD_LETTER_STREAM: &str = "VALLE_RUN_DLQ";
// pub const AUDIT_STREAM: &str = "VALLE_AUDIT_V3";

// #[derive(Debug, Clone)]
// pub struct DockerRuntimeConfig {
//     /// `docker` binary to invoke.
//     pub docker_binary: String,
//     /// Docker network the workers join. Must be the network Postgres, NATS
//     /// and MinIO are reachable on, because the addresses below are resolved
//     /// from inside the container, not from the daemon's point of view.
//     pub network: String,
//     /// NATS URL *as the containers see it*.
//     pub container_nats_url: String,
//     /// NATS URL this daemon uses to create streams and consumers.
//     pub control_nats_url: String,
//     /// MinIO endpoint *as the containers see it*.
//     pub container_minio_endpoint: String,
//     pub minio_region: String,
//     pub minio_access_key: String,
//     pub minio_secret_key: String,
//     pub minio_allow_http: bool,
//     /// `store:bucket` read routes granted to the worker.
//     pub minio_read_routes: String,
//     pub output_store: String,
//     pub output_bucket: String,
//     /// The public descriptor verification keyring, as JSON.
//     pub descriptor_keys_json: String,
//     /// Optional read-only data clients, granted only when a binding asks.
//     pub clickhouse_url: Option<String>,
//     pub postgres_url: Option<String>,
//     /// How long a container may take to report healthy.
//     pub health_timeout: Duration,
//     pub health_poll: Duration,
//     /// JetStream retention for the work stream.
//     pub stream_max_age: Duration,
// }

// impl DockerRuntimeConfig {
//     pub fn from_environment() -> anyhow::Result<Self> {
//         let control_nats_url = optional("NATS_URL", "nats://127.0.0.1:4222");
//         Ok(Self {
//             docker_binary: optional("VALLE_DOCKER_BINARY", "docker"),
//             network: optional("VALLE_DOCKER_NETWORK", "valle_default"),
//             container_nats_url: optional("VALLE_CONTAINER_NATS_URL", "nats://nats:4222"),
//             control_nats_url,
//             container_minio_endpoint: optional(
//                 "VALLE_CONTAINER_MINIO_ENDPOINT",
//                 "http://minio:9000",
//             ),
//             minio_region: optional("MINIO_REGION", "us-east-1"),
//             minio_access_key: required("MINIO_ACCESS_KEY")?,
//             minio_secret_key: required("MINIO_SECRET_KEY")?,
//             minio_allow_http: boolean("MINIO_ALLOW_HTTP", false)?,
//             minio_read_routes: optional(
//                 "VWORKER_MINIO_READ_ROUTES",
//                 "primary:valle-plans,primary:valle-evidence,primary:valle-components",
//             ),
//             output_store: optional("VWORKER_OUTPUT_STORE", "primary"),
//             output_bucket: optional("VWORKER_OUTPUT_BUCKET", "valle-results"),
//             descriptor_keys_json: required("VWORKER_DESCRIPTOR_KEYS_JSON")?,
//             clickhouse_url: std::env::var("VWORKER_CLICKHOUSE_URL").ok(),
//             postgres_url: std::env::var("VWORKER_POSTGRES_URL").ok(),
//             health_timeout: Duration::from_secs(
//                 optional("VALLE_DOCKER_HEALTH_TIMEOUT_SECONDS", "90").parse()?,
//             ),
//             health_poll: Duration::from_millis(
//                 optional("VALLE_DOCKER_HEALTH_POLL_MS", "1000").parse()?,
//             ),
//             stream_max_age: Duration::from_secs(
//                 optional("VALLE_STREAM_MAX_AGE_SECONDS", "86400").parse()?,
//             ),
//         })
//     }

//     /// Creates a config suitable for control operations (stopping or probing
//     /// containers) without requiring worker runtime launch secrets.
//     pub fn control_from_environment() -> Self {
//         Self {
//             docker_binary: optional("VALLE_DOCKER_BINARY", "docker"),
//             network: optional("VALLE_DOCKER_NETWORK", "valle_default"),
//             container_nats_url: String::new(),
//             control_nats_url: optional("NATS_URL", "nats://127.0.0.1:4222"),
//             container_minio_endpoint: String::new(),
//             minio_region: String::new(),
//             minio_access_key: String::new(),
//             minio_secret_key: String::new(),
//             minio_allow_http: false,
//             minio_read_routes: String::new(),
//             output_store: String::new(),
//             output_bucket: String::new(),
//             descriptor_keys_json: String::new(),
//             clickhouse_url: None,
//             postgres_url: None,
//             health_timeout: Duration::from_secs(
//                 optional("VALLE_DOCKER_HEALTH_TIMEOUT_SECONDS", "90")
//                     .parse()
//                     .unwrap_or(90),
//             ),
//             health_poll: Duration::from_millis(
//                 optional("VALLE_DOCKER_HEALTH_POLL_MS", "1000")
//                     .parse()
//                     .unwrap_or(1000),
//             ),
//             stream_max_age: Duration::from_secs(86400),
//         }
//     }
// }

// pub struct DockerActuator {
//     config: DockerRuntimeConfig,
//     jetstream: Option<async_nats::jetstream::Context>,
// }

// impl DockerActuator {
//     /// Connects the control-plane NATS client used to create topology.
//     pub async fn connect(config: DockerRuntimeConfig) -> anyhow::Result<Self> {
//         let client = async_nats::connect(&config.control_nats_url)
//             .await
//             .map_err(|error| {
//                 anyhow::anyhow!(
//                     "could not reach NATS at {} to create topology: {error}",
//                     config.control_nats_url
//                 )
//             })?;
//         Ok(Self::with_jetstream(
//             config,
//             async_nats::jetstream::new(client),
//         ))
//     }
//pub struct DockerActuator {
//     config: DockerRuntimeConfig,
//     jetstream: Option<async_nats::jetstream::Context>,
// }

// impl DockerActuator {
//     /// Connects the control-plane NATS client used to create topology.
//     pub async fn connect(config: DockerRuntimeConfig) -> anyhow::Result<Self> {
//         let client = async_nats::connect(&config.control_nats_url)
//             .await
//             .map_err(|error| {
//                 anyhow::anyhow!(
//                     "could not reach NATS at {} to create topology: {error}",
//                     config.control_nats_url
//                 )
//             })?;
//         Ok(Self::with_jetstream(
//             config,
//             async_nats::jetstream::new(client),
//         ))
//     }

//     pub fn with_jetstream(
//         config: DockerRuntimeConfig,
//         jetstream: async_nats::jetstream::Context,
//     ) -> Self {
//         Self {
//             config,
//             jetstream: Some(jetstream),
//         }
//     }

//     /// Connects an actuator for control operations, optionally connecting to NATS
//     /// JetStream if reachable for consumer cleanup.
//     pub async fn control_connect() -> anyhow::Result<Self> {
//         let config = DockerRuntimeConfig::control_from_environment();
//         let jetstream = match async_nats::connect(&config.control_nats_url).await {
//             Ok(client) => Some(async_nats::jetstream::new(client)),
//             Err(error) => {
//                 tracing::debug!("NATS not available for control actuator: {error}");
//                 None
//             }
//         };
//         Ok(Self { config, jetstream })
//     }

//     /// Creates an actuator configured for control/inspection operations without
//     /// requiring a NATS connection or worker credentials.
//     pub fn control_from_environment() -> Self {
//         Self {
//             config: DockerRuntimeConfig::control_from_environment(),
//             jetstream: None,
//         }
//     }

//     /// Verifies the worker image exists locally before anything is started.
//     ///struct DockerOutput {
//     success: bool,
//     stdout: String,
//     stderr: String,
// }

//     /// `valle/vworker:dev` is built locally, so letting Docker try to pull it
//     /// produces a registry error that reads like a network fault instead of
//     /// "you have not built the image yet".
//     async fn require_image(&self, image: &str) -> anyhow::Result<()> {
//         let output = self.docker(&["image", "inspect", image]).await?;
//         anyhow::ensure!(
//             output.success,
//             "worker image `{image}` is not present locally; build it first \
//              (see crates/vworker/Dockerfile.md for the sibling-repository build command)"
//         );
//         Ok(())
//     }
struct DockerOutput {
//     success: bool,
//     stdout: String,
//     stderr: String,
// }

//     async fn require_network(&self) -> anyhow::Result<()> {
//         let output = self
//             .docker(&["network", "inspect", &self.config.network])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "Docker network `{}` does not exist; start the local Compose infrastructure first",
//             self.config.network
//         );
//         Ok(())
//     }

//     async fn docker(&self, arguments: &[&str]) -> anyhow::Result<DockerOutput> {
//         let output = Command::new(&self.config.docker_binary)
//             .args(arguments)
//             .output()
//             .await
//             .map_err(|error| {
//                 anyhow::anyhow!(
//                     "could not run `{} {}`: {error}",
//                     self.config.docker_binary,
//                     arguments.join(" ")
//                 )
//             })?;
//         Ok(DockerOutput {
//             success: output.status.success(),
//             stdout: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
//             stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
//         })
//     }

//     /// Creates the shared work/result/dead-letter/audit streams and the
//     /// runner's durable pull consumer. Keeping the transports in separate
//     /// streams preserves their different retention rules and matches the
//     /// existing local worker demo.
//     async fn ensure_runner_topology(
//         &self,
//         _world_id: &str,
//         plan: &SystemRunnerPlan,
//     ) -> anyhow::Result<()> {
//         let (input_subject, consumer_name) = match &plan.transport.input {
//             InputTransport::Nats { subject, consumer } => (subject.clone(), consumer.clone()),
//             InputTransport::Local => {
//                 anyhow::bail!(
//                     "runner `{}` cannot be actuated with local input",
//                     plan.tram_id
//                 )
//             }
//         };
//         match &plan.transport.output {
//             OutputTransport::Nats { .. } => {}
//             OutputTransport::Stdout => anyhow::bail!(
//                 "runner `{}` cannot be actuated with stdout output",
//                 plan.tram_id
//             ),
//         }

//         let runs = self
//             .ensure_stream(
//                 RUNS_STREAM,
//                 vec!["valle.worlds.*.*.runs".into()],
//                 RetentionPolicy::WorkQueue,
//             )
//             .await?;
//         self.ensure_stream(
//             COMMANDS_STREAM,
//             vec!["valle.worlds.*.*.commands".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;
//         self.ensure_stream(
//             DEAD_LETTER_STREAM,
//             vec!["valle.worlds.*.*.runs.dead".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;
//         self.ensure_stream(
//             AUDIT_STREAM,
//             vec!["valle.audit.>".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;

//         runs.create_consumer(async_nats::jetstream::consumer::pull::Config {
//             durable_name: Some(consumer_name.clone()),
//             filter_subject: input_subject.clone(),
//             ack_policy: async_nats::jetstream::consumer::AckPolicy::Explicit,
//             ack_wait: Duration::from_secs(60),
//             max_deliver: 5,
//             ..Default::default()
//         })
//         .await
//         .map_err(|error| {
//             anyhow::anyhow!(
//                 "could not create consumer `{consumer_name}` on `{input_subject}`: {error}"
//             )
//         })?;
//         Ok(())
//     }

//     async fn ensure_stream(
//         &self,
//         name: &str,
//         subjects: Vec<String>,
//         retention: RetentionPolicy,
//     ) -> anyhow::Result<async_nats::jetstream::stream::Stream> {
//         let jetstream = self.jetstream.as_ref().ok_or_else(|| {
//             anyhow::anyhow!("NATS JetStream client is not connected on this actuator")
//         })?;
//         jetstream
//             .get_or_create_stream(async_nats::jetstream::stream::Config {
//                 name: name.to_owned(),
//                 subjects,
//                 retention,
//                 max_age: self.config.stream_max_age,
//                 ..Default::default()
//             })
//             .await
//             .map_err(|error| anyhow::anyhow!("could not create stream `{name}`: {error}"))
//     }

//     /// Environment for one worker container. Mirrors what `kubernetes::render`
//     /// puts in a pod, so the two runtimes stay observably equivalent.
//     fn container_environment(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         container_name: &str,
//     ) -> BTreeMap<String, String> {
//         let mut environment = BTreeMap::new();
//         let mut set = |key: &str, value: String| {
//             environment.insert(key.to_owned(), value);
//         };

//         set("VWORKER_PLAN_STORE", runner.object.store_id().to_owned());
//         set("VWORKER_PLAN_BUCKET", runner.object.bucket().to_owned());
//         set("VWORKER_PLAN_KEY", runner.object.object_key().to_owned());
//         set(
//             "VWORKER_PLAN_BLAKE3",
//             runner.object.digest().hex().to_owned(),
//         );
//         set(
//             "VWORKER_DEPLOYMENT_ID",
//             deployment.deployment_id.to_string(),
//         );
//         set("VWORKER_INSTANCE_ID", container_name.to_owned());
//         set(
//             "VWORKER_MINIO_READ_ROUTES",
//             self.config.minio_read_routes.clone(),
//         );
//         set("VWORKER_OUTPUT_STORE", self.config.output_store.clone());
//         set("VWORKER_OUTPUT_BUCKET", self.config.output_bucket.clone());
//         set(
//             "VWORKER_DESCRIPTOR_KEYS_JSON",
//             self.config.descriptor_keys_json.clone(),
//         );
//         set(
//             "MINIO_ENDPOINT",
//             self.config.container_minio_endpoint.clone(),
//         );
//         set("MINIO_REGION", self.config.minio_region.clone());
//         set("MINIO_ACCESS_KEY", self.config.minio_access_key.clone());
//         set("MINIO_SECRET_KEY", self.config.minio_secret_key.clone());
//         set("MINIO_ALLOW_HTTP", self.config.minio_allow_http.to_string());
//         set("NATS_URL", self.config.container_nats_url.clone());

//         // Data clients are granted only when a binding in this exact plan
//         // asked for the capability — the same opt-in rule the planner applies.
//         if requires(runner, HostCapability::ReadClickhouse)
//             && let Some(url) = &self.config.clickhouse_url
//         {
//             set("VWORKER_CLICKHOUSE_URL", url.clone());
//         }
//         if requires(runner, HostCapability::ReadPostgres)
//             && let Some(url) = &self.config.postgres_url
//         {
//             set("VWORKER_POSTGRES_URL", url.clone());
//         }
//         environment
//     }

//     async fn start_replica(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         replica: u32,
//     ) -> anyhow::Result<RunnerInstance> {
//         let container_name = container_name(&deployment.world_id, &runner.plan.tram_id, replica);

//         let environment = self.container_environment(deployment, runner, &container_name);
//         let environment_file = EnvironmentFile::write(&container_name, &environment)?;

//         let deployment_id = deployment.deployment_id.to_string();
//         let replica_label = replica.to_string();
//         let plan_digest = runner.object.digest().hex().to_owned();
//         let labels = [
//             format!("{LABEL_MANAGED_BY}={MANAGED_BY}"),
//             format!("{LABEL_DEPLOYMENT}={deployment_id}"),
//             format!("{LABEL_WORLD}={}", deployment.world_id),
//             format!("{LABEL_RUNNER}={}", runner.plan.tram_id),
//             format!("{LABEL_REPLICA}={replica_label}"),
//             format!("{LABEL_PLAN_DIGEST}={plan_digest}"),
//         ];

//         let mut arguments = vec![
//             "run".to_owned(),
//             "--detach".to_owned(),
//             "--name".to_owned(),
//             container_name.clone(),
//             "--network".to_owned(),
//             self.config.network.clone(),
//             "--restart".to_owned(),
//             "unless-stopped".to_owned(),
//             // Secrets reach the container through a 0600 env file rather than
//             // argv, so they never appear in `ps` output on the host.
//             "--env-file".to_owned(),
//             environment_file.path.display().to_string(),
//         ];
//         for label in &labels {
//             arguments.push("--label".to_owned());
//             arguments.push(label.clone());
//         }
//         arguments.push(deployment.container.image.clone());
//         arguments.extend(deployment.container.args.iter().cloned());

//         let borrowed = arguments.iter().map(String::as_str).collect::<Vec<_>>();
//         let output = self.docker(&borrowed).await?;
//         // The env file has done its job the moment the container is created.
//         drop(environment_file);

//         anyhow::ensure!(
//             output.success,
//             "could not start `{container_name}`: {}",
//             output.stderr
//         );
//         Ok(RunnerInstance {
//             replica,
//             instance_id: output.stdout.clone(),
//             instance_name: container_name,
//         })
//     }

//     /// Polls until every named container reports healthy, or the timeout
//     /// expires. A container that has already exited fails immediately rather
//     /// than burning the whole timeout.
//     async fn wait_for_health(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         instances: &[RunnerInstance],
//     ) -> Result<(), String> {
//         let deadline = tokio::time::Instant::now() + self.config.health_timeout;
//         loop {
//             let mut pending = Vec::new();
//             for instance in instances {
//                 let expected = ExpectedInstance {
//                     deployment_id: deployment.deployment_id,
//                     world_id: deployment.world_id.clone(),
//                     runner_id: runner.plan.tram_id.clone(),
//                     replica: instance.replica,
//                     plan_digest: Some(runner.object.digest().hex().to_owned()),
//                 };
//                 match self.probe_expected_instance(&expected).await {
//                     Ok(InstanceProbe::Healthy { .. }) => {}
//                     Ok(InstanceProbe::Pending { .. }) => {
//                         pending.push(instance.instance_name.clone())
//                     }
//                     Ok(InstanceProbe::Failed { reason, .. }) => {
//                         return Err(format!("{} {reason}", instance.instance_name));
//                     }
//                     Err(error) => {
//                         return Err(format!("{} {error}", instance.instance_name));
//                     }
//                 }
//             }
//             if pending.is_empty() {
//                 return Ok(());
//             }
//             if tokio::time::Instant::now() >= deadline {
//                 return Err(format!(
//                     "{} did not become healthy within {} seconds",
//                     pending.join(", "),
//                     self.config.health_timeout.as_secs()
//                 ));
//             }
//             tokio::time::sleep(self.config.health_poll).await;
//         }
//     }

//     pub async fn probe_expected_instance(
//         &self,
//         expected: &ExpectedInstance,
//     ) -> anyhow::Result<InstanceProbe> {
//         let container_name =
//             container_name(&expected.world_id, &expected.runner_id, expected.replica);
//         let output = match self.docker(&["inspect", &container_name]).await {
//             Ok(output) if output.success => output,
//             Ok(output) => {
//                 return Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: format!("could not be inspected: {}", output.stderr),
//                 });
//             }
//             Err(error) => {
//                 return Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: error.to_string(),
//                 });
//             }
//         };
//         let Ok(inspected) = serde_json::from_str::<Value>(&output.stdout) else {
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: "produced unreadable inspect output".into(),
//             });
//         };
//         let Some(state) = inspected.get(0).and_then(|entry| entry.get("State")) else {
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: "has no container state".into(),
//             });
//         };
//         if let Err(reason) = verify_managed_labels(&inspected[0], expected) {
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name,
//                 reason,
//             });
//         }
//         let instance_id = inspected
//             .get(0)
//             .and_then(|entry| entry.get("Id"))
//             .and_then(Value::as_str)
//             .unwrap_or("")
//             .to_string();

//         let running = state
//             .get("Running")
//             .and_then(Value::as_bool)
//             .unwrap_or(false);
//         if !running {
//             let code = state.get("ExitCode").and_then(Value::as_i64).unwrap_or(-1);
//             let logs = self.log_tail(&container_name).await;
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: format!("exited with code {code}: {logs}"),
//             });
//         }

//         match state
//             .get("Health")
//             .and_then(|health| health.get("Status"))
//             .and_then(Value::as_str)
//         {
//             Some("healthy") => Ok(InstanceProbe::Healthy {
//                 instance_id,
//                 instance_name: container_name.to_string(),
//             }),
//             Some("unhealthy") => {
//                 let logs = self.log_tail(&container_name).await;
//                 Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: format!("is unhealthy: {logs}"),
//                 })
//             }
//             // "starting", or an image with no HEALTHCHECK at all. In the
//             // latter case fall back to the same probe the image would run.
//             Some(_) => Ok(InstanceProbe::Pending {
//                 instance_id,
//                 instance_name: container_name.to_string(),
//             }),
//             None => match self
//                 .docker(&["exec", &container_name, "vworker", "health"])
//                 .await
//             {
//                 Ok(output) if output.success => Ok(InstanceProbe::Healthy {
//                     instance_id,
//                     instance_name: container_name.to_string(),
//                 }),
//                 _ => Ok(InstanceProbe::Pending {
//                     instance_id,
//                     instance_name: container_name.to_string(),
//                 }),
//             },
//         }
//     }

//     async fn log_tail(&self, container_name: &str) -> String {
//         match self.docker(&["logs", "--tail", "20", container_name]).await {
//             Ok(output) => {
//                 let text = if output.stderr.is_empty() {
//                     output.stdout
//                 } else {
//                     output.stderr
//                 };
//                 if text.is_empty() {
//                     "no container output".into()
//                 } else {
//                     text
//                 }
//             }
//             Err(error) => error.to_string(),
//         }
//     }

//     async fn remove(&self, names: &[String]) -> anyhow::Result<()> {
//         for name in names {
//             let output = self.docker(&["rm", "--force", name]).await?;
//             if !output.success && !output.stderr.contains("No such container") {
//                 anyhow::bail!(
//                     "could not remove managed container `{name}`: {}",
//                     output.stderr
//                 );
//             }
//         }
//         Ok(())
//     }

//     async fn remove_world_containers(&self, world_id: &str) -> anyhow::Result<()> {
//         let managed_filter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let world_filter = format!("label={LABEL_WORLD}={world_id}");
//         let output = self
//             .docker(&[
//                 "ps",
//                 "--all",
//                 "--quiet",
//                 "--filter",
//                 &managed_filter,
//                 "--filter",
//                 &world_filter,
//             ])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "could not list managed containers for world `{world_id}`: {}",
//             output.stderr
//         );
//         let containers = output
//             .stdout
//             .lines()
//             .map(str::trim)
//             .filter(|line| !line.is_empty())
//             .map(str::to_owned)
//             .collect::<Vec<_>>();
//         self.remove(&containers).await
//     }

//     pub async fn remove_deployment_containers(
//         &self,
//         deployment_id: Uuid,
//     ) -> anyhow::Result<Vec<String>> {
//         let managed_filter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let deployment_filter = format!("label={LABEL_DEPLOYMENT}={deployment_id}");
//         let output = self
//             .docker(&[
//                 "ps",
//                 "--all",
//                 "--format",
//                 "{{.Names}}",
//                 "--filter",
//                 &managed_filter,
//                 "--filter",
//                 &deployment_filter,
//             ])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "could not list containers for deployment {deployment_id}: {}",
//             output.stderr
//         );
//         let names = output
//             .stdout
//             .lines()
//             .map(str::trim)
//             .filter(|line| !line.is_empty())
//             .map(str::to_owned)
//             .collect::<Vec<_>>();
//         if !names.is_empty() {
//             self.remove(&names).await?;
//         }
//         Ok(names)
//     }
// }

// #[async_trait]
//     pub fn with_jetstream(
//         config: DockerRuntimeConfig,
//         jetstream: async_nats::jetstream::Context,
//     ) -> Self {
//         Self {
//             config,
//             jetstream: Some(jetstream),
//         }
//     }

//     /// Connects an actuator for control operations, optionally connecting to NATS
//     /// JetStream if reachable for consumer cleanup.
//     pub async fn control_connect() -> anyhow::Result<Self> {
//         let config = DockerRuntimeConfig::control_from_environment();
//         let jetstream = match async_nats::connect(&config.control_nats_url).await {
//             Ok(client) => Some(async_nats::jetstream::new(client)),
//             Err(error) => {
//                 tracing::debug!("NATS not available for control actuator: {error}");
//                 None
//             }
//         };
//         Ok(Self { config, jetstream })
//     }

//     /// Creates an actuator configured for control/inspection operations without
//     /// requiring a NATS connection or worker credentials.
//     pub fn control_from_environment() -> Self {
//         Self {
//             config: DockerRuntimeConfig::control_from_environment(),
//             jetstream: None,
//         }
//     }

//     /// Verifies the worker image exists locally before anything is started.
//     ///
//     /// `valle/vworker:dev` is built locally, so letting Docker try to pull it
//     /// produces a registry error that reads like a network fault instead of
//     /// "you have not built the image yet".
//     async fn require_image(&self, image: &str) -> anyhow::Result<()> {
//         let output = self.docker(&["image", "inspect", image]).await?;
//         anyhow::ensure!(
//             output.success,
//             "worker image `{image}` is not present locally; build it first \
//              (see crates/vworker/Dockerfile.md for the sibling-repository build command)"
//         );
//         Ok(())
//     }
//pub struct DockerActuator {
//     config: DockerRuntimeConfig,
//     jetstream: Option<async_nats::jetstream::Context>,
// }

// impl DockerActuator {
//     /// Connects the control-plane NATS client used to create topology.
//     pub async fn connect(config: DockerRuntimeConfig) -> anyhow::Result<Self> {
//         let client = async_nats::connect(&config.control_nats_url)
//             .await
//             .map_err(|error| {
//                 anyhow::anyhow!(
//                     "could not reach NATS at {} to create topology: {error}",
//                     config.control_nats_url
//                 )
//             })?;
//         Ok(Self::with_jetstream(
//             config,
//             async_nats::jetstream::new(client),
//         ))
//     }

//     pub fn with_jetstream(
//         config: DockerRuntimeConfig,
//         jetstream: async_nats::jetstream::Context,
//     ) -> Self {
//         Self {
//             config,
//             jetstream: Some(jetstream),
//         }
//     }

//     /// Connects an actuator for control operations, optionally connecting to NATS
//     /// JetStream if reachable for consumer cleanup.
//     pub async fn control_connect() -> anyhow::Result<Self> {
//         let config = DockerRuntimeConfig::control_from_environment();
//         let jetstream = match async_nats::connect(&config.control_nats_url).await {
//             Ok(client) => Some(async_nats::jetstream::new(client)),
//             Err(error) => {
//                 tracing::debug!("NATS not available for control actuator: {error}");
//                 None
//             }
//         };
//         Ok(Self { config, jetstream })
//     }

//     /// Creates an actuator configured for control/inspection operations without
//     /// requiring a NATS connection or worker credentials.
//     pub fn control_from_environment() -> Self {
//         Self {
//             config: DockerRuntimeConfig::control_from_environment(),
//             jetstream: None,
//         }
//     }

//     /// Verifies the worker image exists locally before anything is started.
//     ///
//     /// `valle/vworker:dev` is built locally, so letting Docker try to pull it
//     /// produces a registry error that reads like a network fault instead of
//     /// "you have not built the image yet".
//     async fn require_image(&self, image: &str) -> anyhow::Result<()> {
//         let output = self.docker(&["image", "inspect", image]).await?;
//         anyhow::ensure!(
//             output.success,
//             "worker image `{image}` is not present locally; build it first \
//              (see crates/vworker/Dockerfile.md for the sibling-repository build command)"
//         );
//         Ok(())
//     }

//     async fn require_network(&self) -> anyhow::Result<()> {
//         let output = self
//             .docker(&["network", "inspect", &self.config.network])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "Docker network `{}` does not exist; start the local Compose infrastructure first",
//             self.config.network
//         );
//         Ok(())
//     }

//     async fn docker(&self, arguments: &[&str]) -> anyhow::Result<DockerOutput> {
//         let output = Command::new(&self.config.docker_binary)
//             .args(arguments)
//             .output()
//             .await
//             .map_err(|error| {
//                 anyhow::anyhow!(
//                     "could not run `{} {}`: {error}",
//                     self.config.docker_binary,
//                     arguments.join(" ")
//                 )
//             })?;
//         Ok(DockerOutput {
//             success: output.status.success(),
//             stdout: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
//             stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
//         })
//     }

//     /// Creates the shared work/result/dead-letter/audit streams and the
//     /// runner's durable pull consumer. Keeping the transports in separate
//     /// streams preserves their different retention rules and matches the
//     /// existing local worker demo.
//     async fn ensure_runner_topology(
//         &self,
//         _world_id: &str,
//         plan: &SystemRunnerPlan,
//     ) -> anyhow::Result<()> {
//         let (input_subject, consumer_name) = match &plan.transport.input {
//             InputTransport::Nats { subject, consumer } => (subject.clone(), consumer.clone()),
//             InputTransport::Local => {
//                 anyhow::bail!(
//                     "runner `{}` cannot be actuated with local input",
//                     plan.tram_id
//                 )
//             }
//         };
//         match &plan.transport.output {
//             OutputTransport::Nats { .. } => {}
//             OutputTransport::Stdout => anyhow::bail!(
//                 "runner `{}` cannot be actuated with stdout output",
//                 plan.tram_id
//             ),
//         }

//         let runs = self
//             .ensure_stream(
//                 RUNS_STREAM,
//                 vec!["valle.worlds.*.*.runs".into()],
//                 RetentionPolicy::WorkQueue,
//             )
//             .await?;
//         self.ensure_stream(
//             COMMANDS_STREAM,
//             vec!["valle.worlds.*.*.commands".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;
//         self.ensure_stream(
//             DEAD_LETTER_STREAM,
//             vec!["valle.worlds.*.*.runs.dead".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;
//         self.ensure_stream(
//             AUDIT_STREAM,
//             vec!["valle.audit.>".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;

//         runs.create_consumer(async_nats::jetstream::consumer::pull::Config {
//             durable_name: Some(consumer_name.clone()),
//             filter_subject: input_subject.clone(),
//             ack_policy: async_nats::jetstream::consumer::AckPolicy::Explicit,
//             ack_wait: Duration::from_secs(60),
//             max_deliver: 5,
//             ..Default::default()
//         })
//         .await
//         .map_err(|error| {
//             anyhow::anyhow!(
//                 "could not create consumer `{consumer_name}` on `{input_subject}`: {error}"
//             )
//         })?;
//         Ok(())
//     }

//     async fn ensure_stream(
//         &self,
//         name: &str,
//         subjects: Vec<String>,
//         retention: RetentionPolicy,
//     ) -> anyhow::Result<async_nats::jetstream::stream::Stream> {
//         let jetstream = self.jetstream.as_ref().ok_or_else(|| {
//             anyhow::anyhow!("NATS JetStream client is not connected on this actuator")
//         })?;
//         jetstream
//             .get_or_create_stream(async_nats::jetstream::stream::Config {
//                 name: name.to_owned(),
//                 subjects,
//                 retention,
//                 max_age: self.config.stream_max_age,
//                 ..Default::default()
//             })
//             .await
//             .map_err(|error| anyhow::anyhow!("could not create stream `{name}`: {error}"))
//     }

//     /// Environment for one worker container. Mirrors what `kubernetes::render`
//     /// puts in a pod, so the two runtimes stay observably equivalent.
//     fn container_environment(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         container_name: &str,
//     ) -> BTreeMap<String, String> {
//         let mut environment = BTreeMap::new();
//         let mut set = |key: &str, value: String| {
//             environment.insert(key.to_owned(), value);
//         };

//         set("VWORKER_PLAN_STORE", runner.object.store_id().to_owned());
//         set("VWORKER_PLAN_BUCKET", runner.object.bucket().to_owned());
//         set("VWORKER_PLAN_KEY", runner.object.object_key().to_owned());
//         set(
//             "VWORKER_PLAN_BLAKE3",
//             runner.object.digest().hex().to_owned(),
//         );
//         set(
//             "VWORKER_DEPLOYMENT_ID",
//             deployment.deployment_id.to_string(),
//         );
//         set("VWORKER_INSTANCE_ID", container_name.to_owned());
//         set(
//             "VWORKER_MINIO_READ_ROUTES",
//             self.config.minio_read_routes.clone(),
//         );
//         set("VWORKER_OUTPUT_STORE", self.config.output_store.clone());
//         set("VWORKER_OUTPUT_BUCKET", self.config.output_bucket.clone());
//         set(
//             "VWORKER_DESCRIPTOR_KEYS_JSON",
//             self.config.descriptor_keys_json.clone(),
//         );
//         set(
//             "MINIO_ENDPOINT",
//             self.config.container_minio_endpoint.clone(),
//         );
//         set("MINIO_REGION", self.config.minio_region.clone());
//         set("MINIO_ACCESS_KEY", self.config.minio_access_key.clone());
//         set("MINIO_SECRET_KEY", self.config.minio_secret_key.clone());
//         set("MINIO_ALLOW_HTTP", self.config.minio_allow_http.to_string());
//         set("NATS_URL", self.config.container_nats_url.clone());

//         // Data clients are granted only when a binding in this exact plan
//         // asked for the capability — the same opt-in rule the planner applies.
//         if requires(runner, HostCapability::ReadClickhouse)
//             && let Some(url) = &self.config.clickhouse_url
//         {
//             set("VWORKER_CLICKHOUSE_URL", url.clone());
//         }
//         if requires(runner, HostCapability::ReadPostgres)
//             && let Some(url) = &self.config.postgres_url
//         {
//             set("VWORKER_POSTGRES_URL", url.clone());
//         }
//         environment
//     }

//     async fn start_replica(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         replica: u32,
//     ) -> anyhow::Result<RunnerInstance> {
//         let container_name = container_name(&deployment.world_id, &runner.plan.tram_id, replica);

//         let environment = self.container_environment(deployment, runner, &container_name);
//         let environment_file = EnvironmentFile::write(&container_name, &environment)?;

//         let deployment_id = deployment.deployment_id.to_string();
//         let replica_label = replica.to_string();
//         let plan_digest = runner.object.digest().hex().to_owned();
//         let labels = [
//             format!("{LABEL_MANAGED_BY}={MANAGED_BY}"),
//             format!("{LABEL_DEPLOYMENT}={deployment_id}"),
//             format!("{LABEL_WORLD}={}", deployment.world_id),
//             format!("{LABEL_RUNNER}={}", runner.plan.tram_id),
//             format!("{LABEL_REPLICA}={replica_label}"),
//             format!("{LABEL_PLAN_DIGEST}={plan_digest}"),
//         ];

//         let mut arguments = vec![
//             "run".to_owned(),
//             "--detach".to_owned(),
//             "--name".to_owned(),
//             container_name.clone(),
//             "--network".to_owned(),
//             self.config.network.clone(),
//             "--restart".to_owned(),
//             "unless-stopped".to_owned(),
//             // Secrets reach the container through a 0600 env file rather than
//             // argv, so they never appear in `ps` output on the host.
//             "--env-file".to_owned(),
//             environment_file.path.display().to_string(),
//         ];
//         for label in &labels {
//             arguments.push("--label".to_owned());
//             arguments.push(label.clone());
//         }
//         arguments.push(deployment.container.image.clone());
//         arguments.extend(deployment.container.args.iter().cloned());

//         let borrowed = arguments.iter().map(String::as_str).collect::<Vec<_>>();
//         let output = self.docker(&borrowed).await?;
//         // The env file has done its job the moment the container is created.
//         drop(environment_file);

//         anyhow::ensure!(
//             output.success,
//             "could not start `{container_name}`: {}",
//             output.stderr
//         );
//         Ok(RunnerInstance {
//             replica,
//             instance_id: output.stdout.clone(),
//             instance_name: container_name,
//         })
//     }

//     /// Polls until every named container reports healthy, or the timeout
//     /// expires. A container that has already exited fails immediately rather
//     /// than burning the whole timeout.
//     async fn wait_for_health(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         instances: &[RunnerInstance],
//     ) -> Result<(), String> {
//         let deadline = tokio::time::Instant::now() + self.config.health_timeout;
//         loop {
//             let mut pending = Vec::new();
//             for instance in instances {
//                 let expected = ExpectedInstance {
//                     deployment_id: deployment.deployment_id,
//                     world_id: deployment.world_id.clone(),
//                     runner_id: runner.plan.tram_id.clone(),
//                     replica: instance.replica,
//                     plan_digest: Some(runner.object.digest().hex().to_owned()),
//                 };
//                 match self.probe_expected_instance(&expected).await {
//                     Ok(InstanceProbe::Healthy { .. }) => {}
//                     Ok(InstanceProbe::Pending { .. }) => {
//                         pending.push(instance.instance_name.clone())
//                     }
//                     Ok(InstanceProbe::Failed { reason, .. }) => {
//                         return Err(format!("{} {reason}", instance.instance_name));
//                     }
//                     Err(error) => {
//                         return Err(format!("{} {error}", instance.instance_name));
//                     }
//                 }
//             }
//             if pending.is_empty() {
//                 return Ok(());
//             }
//             if tokio::time::Instant::now() >= deadline {
//                 return Err(format!(
//                     "{} did not become healthy within {} seconds",
//                     pending.join(", "),
//                     self.config.health_timeout.as_secs()
//                 ));
//             }
//             tokio::time::sleep(self.config.health_poll).await;
//         }
//     }

//     pub async fn probe_expected_instance(
//         &self,
//         expected: &ExpectedInstance,
//     ) -> anyhow::Result<InstanceProbe> {
//         let container_name =
//             container_name(&expected.world_id, &expected.runner_id, expected.replica);
//         let output = match self.docker(&["inspect", &container_name]).await {
//             Ok(output) if output.success => output,
//             Ok(output) => {
//                 return Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: format!("could not be inspected: {}", output.stderr),
//                 });
//             }
//             Err(error) => {
//                 return Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: error.to_string(),
//                 });
//             }
//         };
//         let Ok(inspected) = serde_json::from_str::<Value>(&output.stdout) else {
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: "produced unreadable inspect output".into(),
//             });
//         };
//         let Some(state) = inspected.get(0).and_then(|entry| entry.get("State")) else {
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: "has no container state".into(),
//             });
//         };
//         if let Err(reason) = verify_managed_labels(&inspected[0], expected) {
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name,
//                 reason,
//             });
//         }
//         let instance_id = inspected
//             .get(0)
//             .and_then(|entry| entry.get("Id"))
//             .and_then(Value::as_str)
//             .unwrap_or("")
//             .to_string();

//         let running = state
//             .get("Running")
//             .and_then(Value::as_bool)
//             .unwrap_or(false);
//         if !running {
//             let code = state.get("ExitCode").and_then(Value::as_i64).unwrap_or(-1);
//             let logs = self.log_tail(&container_name).await;
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: format!("exited with code {code}: {logs}"),
//             });
//         }

//         match state
//             .get("Health")
//             .and_then(|health| health.get("Status"))
//             .and_then(Value::as_str)
//         {
//             Some("healthy") => Ok(InstanceProbe::Healthy {
//                 instance_id,
//                 instance_name: container_name.to_string(),
//             }),
//             Some("unhealthy") => {
//                 let logs = self.log_tail(&container_name).await;
//                 Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: format!("is unhealthy: {logs}"),
//                 })
//             }
//             // "starting", or an image with no HEALTHCHECK at all. In the
//             // latter case fall back to the same probe the image would run.
//             Some(_) => Ok(InstanceProbe::Pending {
//                 instance_id,
//                 instance_name: container_name.to_string(),
//             }),
//             None => match self
//                 .docker(&["exec", &container_name, "vworker", "health"])
//                 .await
//             {
//                 Ok(output) if output.success => Ok(InstanceProbe::Healthy {
//                     instance_id,
//                     instance_name: container_name.to_string(),
//                 }),
//                 _ => Ok(InstanceProbe::Pending {
//                     instance_id,
//                     instance_name: container_name.to_string(),
//                 }),
//             },
//         }
//     }

//     async fn log_tail(&self, container_name: &str) -> String {
//         match self.docker(&["logs", "--tail", "20", container_name]).await {
//             Ok(output) => {
//                 let text = if output.stderr.is_empty() {
//                     output.stdout
//                 } else {
//                     output.stderr
//                 };
//                 if text.is_empty() {
//                     "no container output".into()
//                 } else {
//                     text
//                 }
//             }
//             Err(error) => error.to_string(),
//         }
//     }

//     async fn remove(&self, names: &[String]) -> anyhow::Result<()> {
//         for name in names {
//             let output = self.docker(&["rm", "--force", name]).await?;
//             if !output.success && !output.stderr.contains("No such container") {
//                 anyhow::bail!(
//                     "could not remove managed container `{name}`: {}",
//                     output.stderr
//                 );
//             }
//         }
//         Ok(())
//     }

//     async fn remove_world_containers(&self, world_id: &str) -> anyhow::Result<()> {
//         let managed_filter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let world_filter = format!("label={LABEL_WORLD}={world_id}");
//         let output = self
//             .docker(&[
//                 "ps",
//                 "--all",
//                 "--quiet",
//                 "--filter",
//                 &managed_filter,
//                 "--filter",
//                 &world_filter,
//             ])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "could not list managed containers for world `{world_id}`: {}",
//             output.stderr
//         );
//         let containers = output
//             .stdout
//             .lines()
//             .map(str::trim)
//             .filter(|line| !line.is_empty())
//             .map(str::to_owned)
//             .collect::<Vec<_>>();
//         self.remove(&containers).await
//     }

//     pub async fn remove_deployment_containers(
//         &self,
//         deployment_id: Uuid,
//     ) -> anyhow::Result<Vec<String>> {
//         let managed_filter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let deployment_filter = format!("label={LABEL_DEPLOYMENT}={deployment_id}");
//         let output = self
//             .docker(&[
//                 "ps",
//                 "--all",
//                 "--format",
//                 "{{.Names}}",
//                 "--filter",
//                 &managed_filter,
//                 "--filter",
//                 &deployment_filter,
//             ])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "could not list containers for deployment {deployment_id}: {}",
//             output.stderr
//         );
//         let names = output
//             .stdout
//             .lines()
//             .map(str::trim)
//             .filter(|line| !line.is_empty())
//             .map(str::to_owned)
//             .collect::<Vec<_>>();
//         if !names.is_empty() {
//             self.remove(&names).await?;
//         }
//         Ok(names)
//     }
// }

// #[async_trait]
//     async fn require_network(&self) -> anyhow::Result<()> {
//         let output = self
//             .docker(&["network", "inspect", &self.config.network])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "Docker network `{}` does not exist; start the local Compose infrastructure first",
//             self.config.network
//         );
//         Ok(())
//     }

//     async fn docker(&self, arguments: &[&str]) -> anyhow::Result<DockerOutput> {
//         let output = Command::new(&self.config.docker_binary)
//             .args(arguments)
//             .output()
//             .await
//             .map_err(|error| {
//                 anyhow::anyhow!(
//                     "could not run `{} {}`: {error}",
//                     self.config.docker_binary,
//                     arguments.join(" ")
//                 )
//             })?;
//         Ok(DockerOutput {
//             success: output.status.success(),
//             stdout: String::from_utf8_lossy(&output.stdout).trim().to_owned(),
//             stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
//         })
//     }

//     /// Creates the shared work/result/dead-letter/audit streams and the
//     /// runner's durable pull consumer. Keeping the transports in separate
//     /// streams preserves their different retention rules and matches the
//     /// existing local worker demo.
//     async fn ensure_runner_topology(
//         &self,
//         _world_id: &str,
//         plan: &SystemRunnerPlan,
//     ) -> anyhow::Result<()> {
//         let (input_subject, consumer_name) = match &plan.transport.input {
//             InputTransport::Nats { subject, consumer } => (subject.clone(), consumer.clone()),
//             InputTransport::Local => {
//                 anyhow::bail!(
//                     "runner `{}` cannot be actuated with local input",
//                     plan.tram_id
//                 )
//             }
//         };
//         match &plan.transport.output {
//             OutputTransport::Nats { .. } => {}
//             OutputTransport::Stdout => anyhow::bail!(
//                 "runner `{}` cannot be actuated with stdout output",
//                 plan.tram_id
//             ),
//         }

//         let runs = self
//             .ensure_stream(
//                 RUNS_STREAM,
//                 vec!["valle.worlds.*.*.runs".into()],
//                 RetentionPolicy::WorkQueue,
//             )
//             .await?;
//         self.ensure_stream(
//             COMMANDS_STREAM,
//             vec!["valle.worlds.*.*.commands".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;
//         self.ensure_stream(
//             DEAD_LETTER_STREAM,
//             vec!["valle.worlds.*.*.runs.dead".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;
//         self.ensure_stream(
//             AUDIT_STREAM,
//             vec!["valle.audit.>".into()],
//             RetentionPolicy::Limits,
//         )
//         .await?;

//         runs.create_consumer(async_nats::jetstream::consumer::pull::Config {
//             durable_name: Some(consumer_name.clone()),
//             filter_subject: input_subject.clone(),
//             ack_policy: async_nats::jetstream::consumer::AckPolicy::Explicit,
//             ack_wait: Duration::from_secs(60),
//             max_deliver: 5,
//             ..Default::default()
//         })
//         .await
//         .map_err(|error| {
//             anyhow::anyhow!(
//                 "could not create consumer `{consumer_name}` on `{input_subject}`: {error}"
//             )
//         })?;
//         Ok(())
//     }

//     async fn ensure_stream(
//         &self,
//         name: &str,
//         subjects: Vec<String>,
//         retention: RetentionPolicy,
//     ) -> anyhow::Result<async_nats::jetstream::stream::Stream> {
//         let jetstream = self.jetstream.as_ref().ok_or_else(|| {
//             anyhow::anyhow!("NATS JetStream client is not connected on this actuator")
//         })?;
//         jetstream
//             .get_or_create_stream(async_nats::jetstream::stream::Config {
//                 name: name.to_owned(),
//                 subjects,
//                 retention,
//                 max_age: self.config.stream_max_age,
//                 ..Default::default()
//             })
//             .await
//             .map_err(|error| anyhow::anyhow!("could not create stream `{name}`: {error}"))
//     }

//     /// Environment for one worker container. Mirrors what `kubernetes::render`
//     /// puts in a pod, so the two runtimes stay observably equivalent.
//     fn container_environment(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         container_name: &str,
//     ) -> BTreeMap<String, String> {
//         let mut environment = BTreeMap::new();
//         let mut set = |key: &str, value: String| {
//             environment.insert(key.to_owned(), value);
//         };

//         set("VWORKER_PLAN_STORE", runner.object.store_id().to_owned());
//         set("VWORKER_PLAN_BUCKET", runner.object.bucket().to_owned());
//         set("VWORKER_PLAN_KEY", runner.object.object_key().to_owned());
//         set(
//             "VWORKER_PLAN_BLAKE3",
//             runner.object.digest().hex().to_owned(),
//         );
//         set(
//             "VWORKER_DEPLOYMENT_ID",
//             deployment.deployment_id.to_string(),
//         );
//         set("VWORKER_INSTANCE_ID", container_name.to_owned());
//         set(
//             "VWORKER_MINIO_READ_ROUTES",
//             self.config.minio_read_routes.clone(),
//         );
//         set("VWORKER_OUTPUT_STORE", self.config.output_store.clone());
//         set("VWORKER_OUTPUT_BUCKET", self.config.output_bucket.clone());
//         set(
//             "VWORKER_DESCRIPTOR_KEYS_JSON",
//             self.config.descriptor_keys_json.clone(),
//         );
//         set(
//             "MINIO_ENDPOINT",
//             self.config.container_minio_endpoint.clone(),
//         );
//         set("MINIO_REGION", self.config.minio_region.clone());
//         set("MINIO_ACCESS_KEY", self.config.minio_access_key.clone());
//         set("MINIO_SECRET_KEY", self.config.minio_secret_key.clone());
//         set("MINIO_ALLOW_HTTP", self.config.minio_allow_http.to_string());
//         set("NATS_URL", self.config.container_nats_url.clone());

//         // Data clients are granted only when a binding in this exact plan
//         // asked for the capability — the same opt-in rule the planner applies.
//         if requires(runner, HostCapability::ReadClickhouse)
//             && let Some(url) = &self.config.clickhouse_url
//         {
//             set("VWORKER_CLICKHOUSE_URL", url.clone());
//         }
//         if requires(runner, HostCapability::ReadPostgres)
//             && let Some(url) = &self.config.postgres_url
//         {
//             set("VWORKER_POSTGRES_URL", url.clone());
//         }
//         environment
//     }

//     async fn start_re:bplica(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         replica: u32,
//     ) -> anyhow::Result<RunnerInstance> {
//         let container_name = container_name(&deployment.world_id, &runner.plan.tram_id, replica);

//         let environment = self.container_environment(deployment, runner, &container_name);
//         let environment_file = EnvironmentFile::write(&container_name, &environment)?;

//         let deployment_id = deployment.deployment_id.to_string();
//         let replica_label = replica.to_string();
//         let plan_digest = runner.object.digest().hex().to_owned();
//         let labels = [
//             format!("{LABEL_MANAGED_BY}={MANAGED_BY}"),
//             format!("{LABEL_DEPLOYMENT}={deployment_id}"),
//             format!("{LABEL_WORLD}={}", deployment.world_id),
//             format!("{LAB:bEL_RUNNER}={}", runner.plan.tram_id),
//             format!("{LABEL_REPLICA}={replica_label}"),
//             format!("{LABEL_PLAN_DIGEST}={plan_digest}"),
//         ];

//         let mut arguments = vec![
//             "run".to_owned(),
//             "--detach".to_owned(),
//             "--name".to_owned(),
//             container_name.clone(),
//             "--network".to_owned(),
//             self.config.network.clone(),
//             "--restart".to_owned(),
//             "unless-stopped".to_owned(),
//             // Secrets reach the container through a 0600 env file rather than
//             // argv, so they never appear in `ps` output on the host.
//             "--env-file".to_owned(),
//             environment_file.path.display().to_string(),
//         ];
//         for label in &labels {
//             arguments.push("--label".to_owned());
//             arguments.push(label.clone());
//         }
//         arguments.push(deployment.container.image.clone());
//         arguments.extend(deployment.container.args.iter().cloned());

//         let borrowed = arguments.iter().map(String::as_str).collect::<Vec<_>>();
//         let output = self.docker(&borrowed).await?;
//         // The env file has done its job the moment the container is created.
//         drop(environment_file);

//         anyhow::ensure!(
//             output.success,
//             "could not start `{container_name}`: {}",
//             output.stderr
//         );
//         Ok(RunnerInstance {
//             replica,
//             instance_id: output.stdout.clone(),
//             instance_name: container_name,
//         })
//     }

//     /// Polls until every named container reports healthy, or the timeout
//     /// expires. A container that has already exited fails immediately rather
//     /// than burning the whole timeout.
//     async fn wait_for_health(
//         &self,
//         deployment: &DeploymentPlan,
//         runner: &crate::proto::deploy::DeployedRunner,
//         instances: &[RunnerInstance],
//     ) -> Result<(), String> {
//         let deadline = tokio::time::Instant::now() + self.config.health_timeout;
//         loop {
//             let mut pending = Vec::new();
//             for instance in instances {
//                 let expected = ExpectedInstance {
//                     deployment_id: deployment.deployment_id,
//                     world_id: deployment.world_id.clone(),
//                     runner_id: runner.plan.tram_id.clone(),
//                     replica: instance.replica,
//                     plan_digest: Some(runner.object.digest().hex().to_owned()),
//                 };
//                 match self.probe_expected_instance(&expected).await {
//                     Ok(InstanceProbe::Healthy { .. }) => {}
//                     Ok(InstanceProbe::Pending { .. }) => {
//                         pending.push(instance.instance_name.clone())
//                     }
//                     Ok(InstanceProbe::Failed { reason, .. }) => {
//                         return Err(format!("{} {reason}", instance.instance_name));
//                     }
//                     Err(error) => {
//                         return Err(format!("{} {error}", instance.instance_name));
//                     }
//                 }
//             }
//             if pending.is_empty() {
//                 return Ok(());
//             }
//             if tokio::time::Instant::now() >= deadline {
//                 return Err(format!(
//                     "{} did not become healthy within {} seconds",
//                     pending.join(", "),
//                     self.config.health_timeout.as_secs()
//                 ));
//             }
//             tokio::time::sleep(self.config.health_poll).await;
//         }
//     }

//     pub async fn probe_expected_instance(
//         &self,
//         expected: &ExpectedInstance,
//     ) -> anyhow::Result<InstanceProbe> {
//         let container_name =
//             container_name(&expected.world_id, &expected.runner_id, expected.replica);
//         let output = match self.docker(&["inspect", &container_name]).await {
//             Ok(output) if output.success => output,
//             Ok(output) => {
//                 return Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: format!("could not be inspected: {}", output.stderr),
//                 });
//             }
//             Err(error) => {
//                 return Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: error.to_string(),
//                 });
//             }
//         };
//         let Ok(inspected) = serde_json::from_str::<Value>(&output.stdout) else {
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: "produced unreadable inspect output".into(),
//             });
//         };
//         let Some(state) = inspected.get(0).and_then(|entry| entry.get("State")) else {
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: "has no container state".into(),
//             });
//         };
//         if let Err(reason) = verify_managed_labels(&inspected[0], expected) {
//             return O:bk(InstanceProbe::Failed {
//                 instance_name: container_name,
//                 reason,
//             });
//         }
//         let instance_id = inspected
//             .get(0)
//             .and_then(|entry| entry.get("Id"))
//             .and_then(Value::as_str)
//             .unwrap_or("")
//             .to_string();

//         let running = state
//             .get("Running")
//             .and_then(Value::as_bool)
//             .unwrap_or(false);
//         if !running {
//             let code = state.get("ExitCode").and_then(Value::as_i64).unwrap_or(-1);
//             let logs = self.log_tail(&container_name).await;
//             return Ok(InstanceProbe::Failed {
//                 instance_name: container_name.to_string(),
//                 reason: format!("exited with code {code}: {logs}"),
//             });
//         }

//         match state
//             .get("Health")
//             .and_then(|health| health.get("Status"))
//             .and_then(Value::as_str)
//         {
//             Some("healthy") => Ok(InstanceProbe::Healthy {
//                 instance_id,
//                 instance_name: container_name.to_string(),
//             }),
//             Some("unhealthy") => {
//                 let logs = self.log_tail(&container_name).await;
//                 Ok(InstanceProbe::Failed {
//                     instance_name: container_name.to_string(),
//                     reason: format!("is unhealthy: {logs}"),
//                 }):b
//             }
//             // "starting", or an image with no HEALTHCHECK at all. In the
//             // latter case fall back to the same probe the image would run.
//             Some(_) => Ok(InstanceProbe::Pending {
//                 instance_id,
//                 instance_name: container_name.to_string(),
//             }),
//             None => match self
//                 .docker(&["exec", &container_name, "vworker", "health"])
//                 .await
//             {
//                 Ok(output) if output.success => Ok(InstanceProbe::Healthy {
//                     instance_id,
//                     instance_name: container_name.to_string(),
//                 }),
//                 _ => Ok(InstanceProbe::Pending {
//                     instance_id,
//                     instance_name: container_name.to_string(),
//                 }),
//             },
//         }
//     }

//     async fn log_tail(&self, container_name: &str) -> String {
//         match self.docker(&["logs", "--tail", "20", container_name]).await {
//             Ok(output) => {
//                 let text = if output.stderr.is_empty() {
//                     output.stdout
//                 } else {
//                     output.stderr
//                 };
//                 if text.is_empty() {
//                     "no container output".into()
//                 } else {
//                     text
//                 }
//             }:b
//             Err(error) => error.to_string(),
//         }
//     }

//     async fn remove(&self, names: &[String]) -> anyhow::Result<()> {
//         for name in names {
//             let output = self.docker(&["rm", "--force", name]).await?;
//             if !output.success && !output.stderr.contains("No such container") {
//                 anyhow::bail!(
//                     "could not remove managed container `{name}`: {}",
//                     output.stderr
//                 );
//             }
//         }
//         Ok(())
//     }

//     async fn remove_world_containers(&self, world_id: &str) -> anyhow::Result<()> {
//         let managed_filter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let world_filter = format!("label={LABEL_WORLD}={world_id}");
//         let output = self
//             .docker(&[
//                 "ps",
//                 "--all",
//                 "--quiet",
//                 "--filter",
//                 &managed_filter,
//                 "--filter",
//                 &world_filter,
//             ])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "could not list managed containers for world `{world_id}`: {}",
//             output.stderr
//         );
//         let containers = output
//             .stdout
//             .lines()
//             .map(str::trim)
//             .filter(|line| !line.is_empty())
//             .map(str::to_owned)
//             .collect::<Vec<_>>();
//         self.remove(&containers).await
//     }

//     pub async fn remove_deployment_containers(
//         &self,
//         deployment_id: Uuid,
//     ) -> anyhow::Result<Vec<String>> {
//         let managed_filter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let deployment_filter = format!("label={LABEL_DEPLOYMENT}={deployment_id}");
//         let output = self
//             .docker(&[
//                 "ps",
//                 "--all",
//                 "--format",
//                 "{{.Names}}",
//                 "--filter",
//                 &managed_filter,
//                 "--filter",
//                 &deployment_filter,
//             ])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "could not list containers for deployment {deployment_id}: {}",
//             output.stderr
//         );
//         let names = output
//             .stdout
//             .lines()
//             .map(str::trim)
//             .filter(|line| !line.is_empty())
//             .map(str::to_owned)lter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let world_filter = format!("label={LABEL_WORLD}={world_id}");
//         let output = self
//             .docker(
//             .collect::<Vec<_>>();
//         if !names.is_empty() {
//             self.remove(&names).await?;
//         }
//         Ok(names)
//     }
// }

// #[async_trait]
// impl RuntimeActuator for DockerActuator {
//     fn kind(&self) -> &'static str {
//         "docker"
//     }

//     async fn ensure_topology(&self, deployment: &DeploymentPlan) -> anyhow::Result<()> {
//         for runner in &deployment.runners {
//             self.ensure_runner_topology(&deployment.world_id, &runner.plan)
//                 .await?;
//         }
//         Ok(())
//     }

//     async fn apply(&self, deployment: &DeploymentPlan) -> anyhow::Result<Vec<RunnerOutcome>> {
//         self.require_image(&deployment.container.image).await?;
//         self.require_network().await?;
//         // A deployment replaces the currently managed runtime for its world.
//         // Filtering by both ownership and world labels avoids ever deleting
//         // an unrelated container that happens to share our deterministic name.
//         self.remove_world_containers(&deployment.world_id).await?;

//         let mut outcomes = Vec::with_capacity(deployment.runners.len());
//         for (runner_index, runner) in deployment.runners.iter().enumerate() {
//             let mut instances = Vec::new();
//             let mut failure = None;

//             for replica in 0..runner.desired_replicas {
//                 match self.start_replica(deployment, runner, replica).await {
//                     Ok(instance) => instances.push(instance),
//                     Err(error) => {
//                         failure = Some(error.to_string());
//                         break;
//                     }
//                 }
//             }

//             if failure.is_none()
//                 && let Err(reason) = self.wait_for_health(deployment, runner, &instances).await
//             {
//                 failure = Some(reason);
//             }

//             if let Some(mut reason) = failure {
//                 let names = outcomes
//                     .iter()
//                     .flat_map(|outcome: &RunnerOutcome| outcome.instances.iter())
//                     .chain(instances.iter())
//                     .map(|instance| instance.instance_name.clone())
//                     .collect::<Vec<_>>();
//                 if let Err(cleanup_error) = self.remove(&names).await {
//                     reason = format!(
//                         "{reason}; rollback could not remove every started container: {cleanup_error}"
//                     );
//                 }

//                 let failed_runner = runner.plan.tram_id.clone();
//                 let rollback_reason = format!(
//                     "deployment rolled back because runner `{failed_runner}` failed: {reason}"
//                 );
//                 for outcome in &mut outcomes {
//                     outcome.health = RunnerHealth::failed(&rollback_reason);
//                     outcome.instances.clear();
//                 }
//                 outcomes.push(RunnerOutcome {
//                     runner_id: failed_runner,
//                     health: RunnerHealth::failed(&reason),
//                     instances: Vec::new(),
//                 });
//                 for not_started in deployment.runners.iter().skip(runner_index + 1) {
//                     outcomes.push(RunnerOutcome {
//                         runner_id: not_started.plan.tram_id.clone(),
//                         health: RunnerHealth::failed(&rollback_reason),
//                         instances: Vec::new(),
//                     });
//                 }
//                 return Ok(outcomes);
//             }

//             outcomes.push(RunnerOutcome {
//                 runner_id: runner.plan.tram_id.clone(),
//                 health: RunnerHealth::Healthy,
//                 instances,
//             });
//         }
//         Ok(outcomes)
//     }

//     async fn cleanup(&self, deployment: &DeploymentPlan) -> anyhow::Result<RuntimeCleanup> {
//         let instances_removed = self
//             .remove_deployment_containers(deployment.deployment_id)
//             .await?;

//         let mut consumers_removed = Vec::new();
//         if let Some(jetstream) = &self.jetstream {
//             let stream = match jetstream.get_stream(RUNS_STREAM).await {
//                 Ok(stream) => Some(stream),
//                 Err(error) if stream_does_not_exist(&error) => None,
//                 Err(error) => {
//                     anyhow::bail!(
//                         "could not inspect stream `{RUNS_STREAM}` during cleanup: {error}"
//                     )
//                 }
//             };
//             if let Some(stream) = stream {
//                 for runner in &deployment.runners {
//                     let InputTransport::Nats { consumer, .. } = &runner.plan.transport.input else {
//                         continue;
//                     };
//                     match stream.delete_consumer(consumer).await {
//                         Ok(_) => consumers_removed.push(consumer.clone()),
//                         Err(error) if consumer_does_not_exist(&error) => {
//                             tracing::debug!(
//                                 "consumer `{consumer}` was already deleted or not found"
//                             );
//                         }
//                         Err(error) => {
//                             anyhow::bail!("could not delete consumer `{consumer}`: {error}")
//                         }
//                     }
//                 }
//             }
//         } else {
//             let has_nats = deployment
//                 .runners
//                 .iter()
//                 .any(|r| matches!(&r.plan.transport.input, InputTransport::Nats { .. }));
//             if has_nats {
//                 anyhow::bail!(
//                     "cannot clean up NATS consumers for deployment {}: NATS JetStream is not connected on this actuator",
//                     deployment.deployment_id
//                 );
//             }
//         }

//         Ok(RuntimeCleanup {
//             instances_removed,
//             consumers_removed,
//         })
//     }

//     async fn stop(&self, deployment_id: Uuid) -> anyhow::Result<()> {
//         self.remove_deployment_containers(deployment_id)
//             .await
//             .map(|_| ())
//     }

//     async fn stop_world(&self, world_id: &str) -> anyhow::Result<()> {
//         self.remove_world_containers(world_id).await
//     }

//     async fn probe_instance(&self, expected: &ExpectedInstance) -> anyhow::Result<InstanceProbe> {
//         self.probe_expected_instance(expected).await
//     }

//     async fn prune_unexpected(
//         &self,
//         deployment_id: Uuid,
//         expected_names: &[String],
//     ) -> anyhow::Result<Vec<String>> {
//         let managed_filter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let deployment_filter = format!("label={LABEL_DEPLOYMENT}={deployment_id}");
//         let output = self
//             .docker(&[
//                 "ps",
//                 "--all",
//                 "--format",
//                 "{{.Names}}",
//                 "--filter",
//                 &managed_filter,
//                 "--filter",
//                 &deployment_filter,
//             ])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "could not inventory managed containers for deployment {deployment_id}: {}",
//             output.stderr
//         );
//         let expected = expected_names
//             .iter()
//             .map(String::as_str)
//             .collect::<std::collections::BTreeSet<_>>();
//         let unexpected = output
//             .stdout
//             .lines()
//             .map(str::trim)
//             .filter(|name| !name.is_empty() && !expected.contains(name))
//             .map(str::to_owned)
//             .collect::<Vec<_>>();
//         self.remove(&unexpected).await?;
//         Ok(unexpected)
//     }

//     async fn sweep_orphans(
//         &self,
//         active_deployments: &std::collections::HashSet<Uuid>,
//     ) -> anyhow::Result<Vec<String>> {
//         let managed_filter = format!("label={LABEL_MANAGED_BY}={MANAGED_BY}");
//         let output = self
//             .docker(&[
//                 "ps",
//                 "--all",
//                 "--format",
//                 "{{.Names}}\t{{.Label \"valle.dev/deployment-id\"}}",
//                 "--filter",
//                 &managed_filter,
//             ])
//             .await?;
//         anyhow::ensure!(
//             output.success,
//             "could not inventory managed containers for orphan sweep: {}",
//             output.stderr
//         );

//         let mut orphans = Vec::new();
//         for line in output
//             .stdout
//             .lines()
//             .map(str::trim)
//             .filter(|l| !l.is_empty())
//         {
//             let mut parts = line.split('\t');
//             let name = parts.next().unwrap_or("").trim();
//             let dep_str = parts.next().unwrap_or("").trim();
//             if name.is_empty() {
//                 continue;
//             }
//             let is_orphan = match Uuid::parse_str(dep_str) {
//                 Ok(dep_id) => !active_deployments.contains(&dep_id),
//                 Err(_) => true,
//             };
//             if is_orphan {
//                 orphans.push(name.to_owned());
//             }
//         }

//         if !orphans.is_empty() {
//             self.remove(&orphans).await?;
//         }
//         Ok(orphans)
//     }

//     fn instance_name(&self, world_id: &str, runner_id: &str, replica: u32) -> String {
//         container_name(world_id, runner_id, replica)
//     }
// }

// fn stream_does_not_exist(error: &async_nats::jetstream::context::GetStreamError) -> bool {
//     use async_nats::jetstream::{ErrorCode, context::GetStreamErrorKind};

//     matches!(
//         error.kind(),
//         GetStreamErrorKind::JetStream(error)
//             if error.code() == 404 || error.error_code() == ErrorCode::STREAM_NOT_FOUND
//     )
// }

// fn consumer_does_not_exist(error: &async_nats::jetstream::stream::ConsumerError) -> bool {
//     use async_nats::jetstream::{ErrorCode, stream::ConsumerErrorKind};

//     matches!(
//         error.kind(),
//         ConsumerErrorKind::JetStream(error)
//             if error.code() == 404
//                 || error.error_code() == ErrorCode::CONSUMER_NOT_FOUND
//                 || error.error_code() == ErrorCode::CONSUMER_DOES_NOT_EXIST
//     )
// }

// struct DockerOutput {
//     success: bool,
//     stdout: String,
//     stderr: String,
// }

/// A 0600 env file that deletes itself when dropped.
// struct EnvironmentFile {
//     path: PathBuf,
// }

// impl EnvironmentFile {
//     fn write(container_name: &str, environment: &BTreeMap<String, String>) -> anyhow::Result<Self> {
//         let path =
//             std::env::temp_dir().join(format!("valled-{container_name}-{}.env", Uuid::now_v7()));
//         let mut body = String::new();
//         for (key, value) in environment {
//             // `--env-file` is line-oriented with no escaping, so a newline in
//             // a value would silently inject an unrelated variable.
//             anyhow::ensure!(
//                 !value.contains('\n') && !value.contains('\r'),
//                 "environment value for {key} contains a line break"
//             );
//             body.push_str(key);
//             body.push('=');
//             body.push_str(value);
//             body.push('\n');
//         }
//         std::fs::write(&path, body)?;
//         #[cfg(unix)]
//         {
//             use std::os::unix::fs::PermissionsExt as _;
//             std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
//         }
//         Ok(Self { path })
//     }
// }

// impl Drop for EnvironmentFile {
//     fn drop(&mut self) {
//         let _ = std::fs::remove_file(&self.path);
//     }
// }

// fn requires(runner: &crate::proto::deploy::DeployedRunner, capability: HostCapability) -> bool {
//     runner
//         .plan
//         .bindings
//         .iter()
//         .any(|binding| binding.capabilities.contains(&capability))
// }

// fn verify_managed_labels(inspected: &Value, expected: &ExpectedInstance) -> Result<(), String> {
//     let labels = inspected
//         .get("Config")
//         .and_then(|config| config.get("Labels"))
//         .and_then(Value::as_object)
//         .ok_or_else(|| "container has no readable ownership labels".to_owned())?;

//     let deployment_id = expected.deployment_id.to_string();
//     let replica = expected.replica.to_string();
//     let mut required = vec![
//         (LABEL_MANAGED_BY, MANAGED_BY),
//         (LABEL_DEPLOYMENT, deployment_id.as_str()),
//         (LABEL_WORLD, expected.world_id.as_str()),
//         (LABEL_RUNNER, expected.runner_id.as_str()),
//         (LABEL_REPLICA, replica.as_str()),
//     ];
//     if let Some(plan_digest) = expected.plan_digest.as_deref() {
//         required.push((LABEL_PLAN_DIGEST, plan_digest));
//     }

//     for (name, wanted) in required {
//         let actual = labels.get(name).and_then(Value::as_str);
//         if actual != Some(wanted) {
//             return Err(format!(
//                 "container ownership mismatch for label `{name}`: expected `{wanted}`, found `{}`",
//                 actual.unwrap_or("<missing>")
//             ));
//         }
//     }
//     Ok(())
// }

// pub fn container_name(world_id: &str, runner_id: &str, replica: u32) -> String {
//     resource_name(&format!("valle-{world_id}-{runner_id}-{replica}"))
// }

// #[cfg(test)]
// mod tests {
    // use super::*;

    // fn expected_instance() -> ExpectedInstance {
    //     ExpectedInstance {
    //         deployment_id: Uuid::parse_str("00000000-0000-0000-0000-000000000001").unwrap(),
    //         world_id: "demo".into(),
    //         runner_id: "extract".into(),
    //         replica: 0,
    //         plan_digest: Some("abc123".into()),
    //     }
    // }

    // #[test]
    // fn container_names_are_deterministic_and_dns_safe() {
    //     assert_eq!(
    //         container_name("sec-research", "documents", 0),
    //         "valle-sec-research-documents-0"
    //     );
    //     // Same inputs, same name — this is what makes re-applying a
    //     // deployment converge instead of accumulating containers.
    //     assert_eq!(
    //         container_name("sec-research", "documents", 0),
    //         container_name("sec-research", "documents", 0)
    //     );
    //     assert_ne!(
    //         container_name("sec-research", "documents", 0),
    //         container_name("sec-research", "documents", 1)
    //     );
    // }

    // #[test]
    // fn an_environment_value_with_a_line_break_is_rejected() {
    //     let environment = BTreeMap::from([(
    //         "VWORKER_DESCRIPTOR_KEYS_JSON".to_owned(),
    //         "{\n\"key\":\"value\"}".to_owned(),
    //     )]);
    //     assert!(EnvironmentFile::write("test", &environment).is_err());
    // }

    // #[test]
    // fn an_environment_file_is_removed_on_drop() -> anyhow::Result<()> {
    //     let environment = BTreeMap::from([("A".to_owned(), "b".to_owned())]);
    //     let file = EnvironmentFile::write("drop-test", &environment)?;
    //     let path = file.path.clone();
    //     assert!(path.exists());
    //     drop(file);
    //     assert!(!path.exists());
    //     Ok(())
    // }

    // #[test]#[cfg(test)]
// mod tests {
    // fn managed_labels_must_match_the_expected_deployment() {
    //     let expected = expected_instance();
    //     let inspected = serde_json::json!({
    //         "Config": {"Labels": {
    //             LABEL_MANAGED_BY: MANAGED_BY,
    //             LABEL_DEPLOYMENT: expected.deployment_id.to_string(),
    //             LABEL_WORLD: expected.world_id,
    //             LABEL_RUNNER: expected.runner_id,
    //             LABEL_REPLICA: expected.replica.to_string(),
    //             LABEL_PLAN_DIGEST: expected.plan_digest,
    //         }}
    //     });
    //     assert!(verify_managed_labels(&inspected, &expected_instance()).is_ok());

    //     let mut wrong = inspected;
    //     wrong["Config"]["Labels"][LABEL_DEPLOYMENT] = serde_json::json!(Uuid::nil().to_string());
    //     let error = verify_managed_labels(&wrong, &expected_instance()).unwrap_err();
    //     assert!(error.contains("ownership mismatch"));
    // }

    // #[tokio::test]
    // async fn container_removal_failure_is_not_silently_ignored() {
    //     let mut config = DockerRuntimeConfig::control_from_environment();
    //     config.docker_binary = "false".into();
    //     let actuator = DockerActuator {
    //         config,
    //         jetstream: None,
    //     };
    //     let error = actuator
    //         .remove(&["managed-container".into()])
    //         .await
    //         .unwrap_err();
    //     assert!(
    //         error
    //             .to_string()
    //             .contains("could not remove managed container")
    //     );
    // }
}

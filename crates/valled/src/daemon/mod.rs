mod aux;
pub mod config;
mod consts;

use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile};

use crate::{
    daemon::{
        aux::{notification_loop, polling_loop},
        config::VDaemonConfig,
    },
    data::pgsql::postgres::PostgresRepository,
    deploy::{
        actuate::Deployer,
        runtime::{RunnerHealth, RunnerOutcome, RuntimeActuator},
    },
    proto::{deploy::DeploymentPlan, domain::ValangSubmission},
    transport::runtime_events::{DeadlineMonitor, RuntimeEventConsumer},
};

pub struct VDaemon {
    repository: PostgresRepository,
    config: VDaemonConfig,
    worker_id: Uuid,
    deployer: Deployer,
    /// Optional because planning and actuation are separable: a daemon with
    /// no actuator still compiles, plans and publishes, and simply records
    /// that nothing was started.
    actuator: Option<Arc<dyn RuntimeActuator>>,
    /// Event-driven runtime status: the durable NATS consumer and its
    /// silent-death deadline monitor. Both run as independent supervised
    /// tasks alongside submission draining; neither is polled from the same
    /// wake channel submissions use.
    runtime_events: Option<Arc<RuntimeEventConsumer>>,
    deadlines: Option<Arc<DeadlineMonitor>>,
}

impl VDaemon {
    pub fn new(
        repository: PostgresRepository,
        config: VDaemonConfig,
        deployer: Deployer,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            config.claim_batch_size > 0,
            "claim batch size must be positive"
        );
        anyhow::ensure!(
            !config.submission_recovery_interval.is_zero(),
            "submission recovery interval must be positive"
        );
        Ok(Self {
            repository,
            config,
            worker_id: Uuid::now_v7(),
            deployer,
            actuator: None,
            runtime_events: None,
            deadlines: None,
        })
    }

    /// Attaches the runtime that makes published plans real.
    pub fn with_actuator(mut self, actuator: Arc<dyn RuntimeActuator>) -> Self {
        self.actuator = Some(actuator);
        self
    }

    /// Attaches the event-driven runtime-status consumer and its deadline
    /// monitor. The caller (`main.rs`) is responsible for establishing NATS
    /// topology and hydrating deadlines before actuation begins; this only
    /// supervises the already-constructed tasks for the daemon's lifetime.
    pub fn with_runtime_events(
        mut self,
        consumer: Arc<RuntimeEventConsumer>,
        deadlines: Arc<DeadlineMonitor>,
    ) -> Self {
        self.runtime_events = Some(consumer);
        self.deadlines = Some(deadlines);
        self
    }

    pub async fn run(
        self,
        database_url: &str,
        shutdown: watch::Receiver<bool>,
    ) -> anyhow::Result<()> {
        let (wake_tx, mut wake_rx) = mpsc::channel::<()>(1);
        wake_tx.try_send(()).ok();
        let notifier = tokio::spawn(notification_loop(
            database_url.to_owned(),
            wake_tx.clone(),
            shutdown.clone(),
        ));
        let poller = tokio::spawn(polling_loop(
            self.config.submission_recovery_interval,
            wake_tx,
            shutdown.clone(),
        ));
        // Runtime status is event-driven, not paced by the submission wake
        // channel: it gets its own supervised task so a burst of submissions
        // can never delay applying a `Failed`/`Stopped` projection, and vice
        // versa.
        let runtime_consumer_task = self.runtime_events.clone().map(|consumer| {
            let shutdown = shutdown.clone();
            tokio::spawn(async move { consumer.run(shutdown).await })
        });
        let deadline_task = self.deadlines.clone().map(|deadlines| {
            let shutdown = shutdown.clone();
            tokio::spawn(async move {
                deadlines.run(shutdown).await;
            })
        });

        let mut shutdown = shutdown;
        loop {
            tokio::select! {
                wake = wake_rx.recv() => {
                    if wake.is_none() { break; }
                    self.drain_submissions().await?;
                }
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() { break; }
                }
            }
        }
        notifier.await??;
        poller.await??;
        // Joined rather than aborted: ordinary shutdown must not abandon a
        // runtime-event projection or an expiry write that is already
        // partway through committing.
        if let Some(task) = runtime_consumer_task {
            task.await??;
        }
        if let Some(task) = deadline_task {
            task.await?;
        }
        Ok(())
    }

    /// Runs a reconciliation pass against the attached actuator.
    pub async fn reconcile(
        &self,
    ) -> Result<
        crate::data::pgsql::pgpieces::runtime::ReconcileReport,
        crate::proto::error::ControlPlaneError,
    > {
        let Some(actuator) = &self.actuator else {
            return Ok(crate::data::pgsql::pgpieces::runtime::ReconcileReport {
                reconciled_deployments: 0,
                healthy_instances: 0,
                pending_instances: 0,
                failed_instances: 0,
                orphaned_instances_removed: Vec::new(),
                deployments: Vec::new(),
            });
        };
        self.repository
            .reconcile_runtime(actuator.as_ref(), None, None)
            .await
    }

    async fn drain_submissions(&self) -> anyhow::Result<()> {
        loop {
            let submissions = self
                .repository
                .claim_submissions(self.worker_id, self.config.claim_batch_size)
                .await?;
            if submissions.is_empty() {
                return Ok(());
            }
            for submission in submissions {
                self.compile_submission(submission).await?;
            }
        }
    }

    async fn compile_submission(&self, submission: ValangSubmission) -> anyhow::Result<()> {
        let actual_digest = blake3::hash(submission.source.as_bytes())
            .to_hex()
            .to_string();
        if actual_digest != submission.source_digest {
            self.repository
                .reject_submission(
                    submission.id,
                    "source digest does not match submitted bytes",
                )
                .await?;
            return Ok(());
        }

        let profile = match submission.profile.as_str() {
            "valle" => LanguageProfile::Valle,
            "felix" => LanguageProfile::Felix,
            value => {
                self.repository
                    .reject_submission(submission.id, &format!("unknown profile `{value}`"))
                    .await?;
                return Ok(());
            }
        };

        let options = match submission.author_plane.as_str() {
            "system" => CompileOptions::system(profile),
            "workspace" => CompileOptions::workspace(profile),
            value => {
                self.repository
                    .reject_submission(submission.id, &format!("unknown author plane `{value}`"))
                    .await?;
                return Ok(());
            }
        };

        match valang::compile(&submission.source, options) {
            Ok(manifest) => {
                let digest = self
                    .repository
                    .component_manifest(&submission.source, &manifest)
                    .await?;
                match self.deployer.deploy(&digest, &manifest).await {
                    Ok(deployments) => {
                        self.repository
                            .activate_manifest(&submission, &digest, &manifest, &deployments)
                            .await?;
                        // Plans are published and recorded before anything is
                        // started, so a runtime failure leaves an accurate
                        // record of what *should* be running rather than
                        // discarding the deployment.
                        self.actuate(&deployments).await;
                    }
                    Err(error) => {
                        self.repository
                            .fail_manifest_deployment(submission.id, &digest, &error.to_string())
                            .await?
                    }
                }
            }
            Err(error) => {
                self.repository
                    .reject_submission(submission.id, &error.to_string())
                    .await?
            }
        }
        Ok(())
    }

    /// Makes every deployment in an activated manifest real.
    ///
    /// Actuation never propagates its error: the manifest is already
    /// activated and its plans are already published, so a runtime problem is
    /// recorded against the runners it affected and the daemon keeps
    /// draining. Losing the daemon because Docker was down would be a much
    /// worse failure than a runner marked `failed`.
    async fn actuate(&self, deployments: &[DeploymentPlan]) {
        let Some(actuator) = &self.actuator else {
            return;
        };

        for deployment in deployments {
            if let Err(error) = actuator.ensure_topology(deployment).await {
                tracing::error!(
                    deployment_id = %deployment.deployment_id,
                    world_id = %deployment.world_id,
                    %error,
                    "could not create messaging topology; no worker was started"
                );
                self.record_deployment_failure(deployment, &error.to_string())
                    .await;
                continue;
            }

            match actuator.apply(deployment).await {
                Ok(outcomes) => {
                    for outcome in &outcomes {
                        if let RunnerHealth::Failed { reason } = &outcome.health {
                            tracing::error!(
                                deployment_id = %deployment.deployment_id,
                                runner_id = %outcome.runner_id,
                                %reason,
                                "runner did not come up"
                            );
                        }
                    }
                    self.record_outcomes(deployment, actuator.kind(), &outcomes)
                        .await;
                }
                Err(error) => {
                    tracing::error!(
                        deployment_id = %deployment.deployment_id,
                        %error,
                        "runtime actuation could not be attempted"
                    );
                    self.record_deployment_failure(deployment, &error.to_string())
                        .await;
                }
            }
        }
    }

    async fn record_deployment_failure(&self, deployment: &DeploymentPlan, reason: &str) {
        let kind = self
            .actuator
            .as_ref()
            .map_or("unknown", |actuator| actuator.kind());
        let outcomes = deployment
            .runners
            .iter()
            .map(|runner| RunnerOutcome {
                runner_id: runner.plan.tram_id.clone(),
                health: RunnerHealth::failed(reason),
                instances: Vec::new(),
            })
            .collect::<Vec<_>>();
        self.record_outcomes(deployment, kind, &outcomes).await;
    }

    async fn record_outcomes(
        &self,
        deployment: &DeploymentPlan,
        runtime_kind: &str,
        outcomes: &[RunnerOutcome],
    ) {
        let mut all_recorded = true;
        for outcome in outcomes {
            if let Err(error) = self
                .repository
                .record_runner_outcome(deployment.deployment_id, runtime_kind, outcome)
                .await
            {
                all_recorded = false;
                tracing::error!(
                    deployment_id = %deployment.deployment_id,
                    runner_id = %outcome.runner_id,
                    %error,
                    "could not record runner runtime status"
                );
            }
        }
        if all_recorded {
            let status = if outcomes
                .iter()
                .all(|outcome| outcome.health == RunnerHealth::Healthy)
            {
                "healthy"
            } else {
                "failed"
            };
            if let Err(error) = self
                .repository
                .record_deployment_runtime_status(deployment.deployment_id, status)
                .await
            {
                tracing::error!(
                    deployment_id = %deployment.deployment_id,
                    %error,
                    "could not record deployment runtime status"
                );
            }
        }
    }
}

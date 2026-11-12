mod aux;
pub mod config;
mod consts;

use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile};

use crate::{
    daemon::{
        aux::{notification_loop, polling_loop, runtime_control_loop},
        config::VDaemonConfig,
    },
    data::pgsql::postgres::PostgresRepository,
    deploy::{
        actuate::Deployer,
        runtime::{RunnerHealth, RunnerOutcome, RuntimeActuator},
    },
    proto::{deploy::DeploymentPlan, domain::ValangSubmission},
    service::workflow::{WorkflowReadinessCheck, build_workflow_plan},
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
    /// Confirms a routed candidate's router is consuming before promotion.
    /// Without one, a routed deployment cannot activate.
    router_readiness: Option<Arc<dyn WorkflowReadinessCheck>>,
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
        anyhow::ensure!(
            config
                .reconciliation_interval
                .is_none_or(|interval| !interval.is_zero()),
            "reconciliation interval must be positive when enabled"
        );
        Ok(Self {
            repository,
            config,
            worker_id: Uuid::now_v7(),
            deployer,
            actuator: None,
            runtime_events: None,
            deadlines: None,
            router_readiness: None,
        })
    }

    /// Attaches the runtime that makes published plans real.
    pub fn with_actuator(mut self, actuator: Arc<dyn RuntimeActuator>) -> Self {
        self.actuator = Some(actuator);
        self
    }

    /// Attaches the check that a routed candidate's router is ready.
    pub fn with_router_readiness(mut self, readiness: Arc<dyn WorkflowReadinessCheck>) -> Self {
        self.router_readiness = Some(readiness);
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
        // Runtime convergence is independent of submission notifications. It
        // talks to the cluster and may wait on a rollout, so it runs in a
        // separate task rather than delaying new submission claims. Draining
        // shares the task to serialize old-revision cleanup with convergence.
        let runtime_control_task =
            match (self.actuator.as_ref(), self.config.reconciliation_interval) {
                (Some(actuator), Some(interval)) => {
                    let repository = self.repository.clone();
                    let actuator = Arc::clone(actuator);
                    let shutdown = shutdown.clone();
                    Some(tokio::spawn(async move {
                        runtime_control_loop(repository, actuator, interval, shutdown).await;
                    }))
                }
                _ => None,
            };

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
        if let Some(task) = runtime_control_task {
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
                        // A generous margin over the activation timeout so the
                        // submission-claim reclaim sweep can never race a live
                        // stage/actuate/verify/promote attempt still in flight.
                        let claimed_until = chrono::Utc::now()
                            + chrono::Duration::from_std(
                                self.config.activation_timeout + std::time::Duration::from_secs(30),
                            )
                            .unwrap_or(chrono::Duration::seconds(90));
                        self.repository
                            .stage_manifest_deployments(
                                &submission,
                                &digest,
                                &manifest,
                                &deployments,
                                claimed_until,
                            )
                            .await?;
                        // Candidates are actuated and health-verified while
                        // the previous active revision (if any) keeps
                        // serving; only a fully healthy batch is promoted.
                        let verified = match self.actuate_and_verify(&deployments).await {
                            Ok(()) => self
                                .repository
                                .promote_manifest_deployments(submission.id, &digest, &deployments)
                                .await
                                .map_err(|error| {
                                    // A refused promotion rolled back whole;
                                    // the previous revision is still active.
                                    // Abort the candidates rather than
                                    // stopping the daemon.
                                    tracing::error!(
                                        submission_id = %submission.id,
                                        %error,
                                        "candidate promotion was refused"
                                    );
                                    format!("promotion refused: {error}")
                                }),
                            Err(reason) => Err(reason),
                        };
                        match verified {
                            Ok(()) => {}
                            Err(reason) => {
                                self.repository
                                    .abort_manifest_deployments(
                                        submission.id,
                                        &digest,
                                        self.actuator.as_deref(),
                                        &deployments,
                                        &reason,
                                    )
                                    .await?;
                            }
                        }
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

    /// Actuates every staged candidate in a manifest and verifies each one
    /// meets the promotion health bar: every declared runner produced an
    /// outcome, every outcome is healthy, and the activation deadline has
    /// not expired. All deployments in the batch are actuated before any
    /// verdict is reached, so a multi-world manifest promotes or aborts as
    /// one unit rather than partially.
    ///
    /// Returns `Ok(())` when there is no attached actuator at all — a daemon
    /// constructed for planning alone, with nothing to verify.
    async fn actuate_and_verify(&self, deployments: &[DeploymentPlan]) -> Result<(), String> {
        let Some(actuator) = &self.actuator else {
            return Ok(());
        };
        let deadline = tokio::time::Instant::now() + self.config.activation_timeout;
        self.actuate_runners(actuator.as_ref(), deployments, deadline)
            .await?;
        for deployment in deployments {
            if let Err(reason) = self
                .start_router(actuator.as_ref(), deployment, deadline)
                .await
            {
                tracing::error!(
                    deployment_id = %deployment.deployment_id,
                    world_id = %deployment.world_id,
                    %reason,
                    "workflow router did not become ready"
                );
                self.record_deployment_failure(deployment, &reason).await;
                return Err(reason);
            }
        }
        Ok(())
    }

    /// Starts and checks the router of one routed candidate. The plan comes
    /// from the same [`build_workflow_plan`] the scheduler stamps into every
    /// job, so the router validates results against exactly that plan.
    /// Readiness is the scheduler's own check: the router's per-runner result
    /// consumers exist for this deployment.
    async fn start_router(
        &self,
        actuator: &dyn RuntimeActuator,
        deployment: &DeploymentPlan,
        deadline: tokio::time::Instant,
    ) -> Result<(), String> {
        let plan = build_workflow_plan(&self.repository, deployment)
            .await
            .map_err(|error| format!("could not build the workflow plan: {error}"))?;
        let Some(plan) = plan else {
            return Ok(());
        };
        let readiness = self.router_readiness.as_ref().ok_or_else(|| {
            "deployment has workflow routes, but no router readiness check is configured"
                .to_owned()
        })?;
        actuator
            .start_router(deployment, &plan)
            .await
            .map_err(|error| error.to_string())?;
        loop {
            match readiness.check_ready(&plan).await {
                Ok(()) => {
                    tracing::info!(
                        deployment_id = %deployment.deployment_id,
                        routes = plan.routes.len(),
                        "workflow router is ready"
                    );
                    return Ok(());
                }
                Err(error) if tokio::time::Instant::now() >= deadline => {
                    return Err(format!(
                        "workflow router was not ready before the activation deadline: {error}"
                    ));
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_secs(1)).await,
            }
        }
    }

    async fn actuate_runners(
        &self,
        actuator: &dyn RuntimeActuator,
        deployments: &[DeploymentPlan],
        deadline: tokio::time::Instant,
    ) -> Result<(), String> {
        let mut all_healthy = true;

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
                all_healthy = false;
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
                    let expired = tokio::time::Instant::now() >= deadline;
                    let deployment_healthy = !expired
                        && outcomes.len() == deployment.runners.len()
                        && outcomes
                            .iter()
                            .all(|outcome| outcome.health == RunnerHealth::Healthy);
                    if !deployment_healthy {
                        all_healthy = false;
                        if expired {
                            tracing::error!(
                                deployment_id = %deployment.deployment_id,
                                "candidate did not become healthy before the activation deadline"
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
                    all_healthy = false;
                }
            }
        }

        if all_healthy {
            Ok(())
        } else {
            Err("one or more candidate deployments did not become healthy".into())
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

mod aux;
pub mod config;
mod consts;

use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use valang::{CompileOptions, LanguageProfile};

use crate::{
    daemon::{
        aux::{notification_loop, polling_loop},
        config::VDaemonConfig,
    },
    data::pgsql::postgres::PostgresRepository,
    deploy::actuate::Deployer,
    proto::domain::ValangSubmission,
};

pub struct VDaemon {
    repository: PostgresRepository,
    config: VDaemonConfig,
    worker_id: Uuid,
    deployer: Deployer,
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
            !config.poll_interval.is_zero(),
            "poll interval must be positive"
        );
        Ok(Self {
            repository,
            config,
            worker_id: Uuid::now_v7(),
            deployer,
        })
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
            self.config.poll_interval,
            wake_tx,
            shutdown.clone(),
        ));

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
        Ok(())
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
                            .await?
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
}

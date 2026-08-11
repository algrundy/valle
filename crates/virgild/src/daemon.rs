use std::time::Duration;

use sqlx::postgres::PgListener;
use tokio::sync::{mpsc, watch};
use uuid::Uuid;
use virlang::{CompileOptions, LanguageProfile};

use crate::{Deployer, PostgresRepository, VirlangSubmission};

pub const SUBMISSION_CHANNEL: &str = "virlang_submitted";

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub poll_interval: Duration,
    pub claim_batch_size: i64,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(5),
            claim_batch_size: 32,
        }
    }
}

pub struct Daemon {
    repository: PostgresRepository,
    config: DaemonConfig,
    worker_id: Uuid,
    deployer: Deployer,
}

impl Daemon {
    pub fn new(
        repository: PostgresRepository,
        config: DaemonConfig,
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

    async fn compile_submission(&self, submission: VirlangSubmission) -> anyhow::Result<()> {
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
            "virgil" => LanguageProfile::Virgil,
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
        match virlang::compile(&submission.source, options) {
            Ok(manifest) => {
                let digest = self
                    .repository
                    .stage_manifest(&submission.source, &manifest)
                    .await?;
                match self.deployer.deploy(&digest, &manifest).await {
                    Ok(receipt) => {
                        self.repository
                            .activate_manifest(&submission, &digest, &manifest, &receipt)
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

async fn notification_loop(
    database_url: String,
    wake: mpsc::Sender<()>,
    mut shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    loop {
        let connection = PgListener::connect(&database_url).await;
        match connection {
            Ok(mut listener) => {
                listener.listen(SUBMISSION_CHANNEL).await?;
                loop {
                    tokio::select! {
                        notification = listener.recv() => match notification {
                            Ok(_) => { wake.try_send(()).ok(); }
                            Err(error) => {
                                tracing::warn!(%error, "Postgres notification listener disconnected; reconnecting");
                                break;
                            }
                        },
                        changed = shutdown.changed() => {
                            if changed.is_err() || *shutdown.borrow() { return Ok(()); }
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "could not connect Postgres notification listener; retrying")
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {},
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { return Ok(()); }
            }
        }
    }
}

async fn polling_loop(
    poll_interval: Duration,
    wake: mpsc::Sender<()>,
    mut shutdown: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let mut poll = tokio::time::interval(poll_interval);
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = poll.tick() => { wake.try_send(()).ok(); }
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() { return Ok(()); }
            }
        }
    }
}
